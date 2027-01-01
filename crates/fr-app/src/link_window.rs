//! 一台主机的连接（[`LinkPage`]）自己一个窗口：和主窗口并排看、放到另一块屏幕。标题栏就是连接页顶上那一条。
//!
//! 它不在 [`crate::windows`] 的表里：不看着哪台主机、不还原。标签还在原来的窗口里，移回去、关掉时告诉它；那个窗口
//! 已经关了的，移回去交给最前面的窗口。

use fr_ssh::link::{LinkEvent, LinkPage, Parcel};
use fr_ui::app_state::AppState;
use gpui_kit::component::{ActiveTheme as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::workspace::Workspace;

/// 标题栏的高度，和主窗口的一样
const TITLE_HEIGHT: f32 = 44.;

pub(crate) struct LinkWindow {
    page: Entity<LinkPage>,
    owner: WeakEntity<Workspace>,
    titled: SharedString,
    _subscriptions: Vec<Subscription>,
}

impl LinkWindow {
    pub(crate) fn open(
        app: Entity<AppState>,
        parcel: Parcel,
        owner: WeakEntity<Workspace>,
        cx: &mut App,
    ) -> Option<AnyWindowHandle> {
        let options = crate::window_options(crate::windows::beside(cx), cx);
        let handle = std::rc::Rc::new(std::cell::Cell::new(None));
        let told = handle.clone();
        let opened = gpui_kit::open_window(options, cx, move |window, cx| {
            told.set(Some(window.window_handle()));
            cx.new(|cx| Self::new(app, parcel, owner, window, cx))
        });
        match opened {
            Ok(_) => handle.get(),
            Err(err) => {
                log::error!("Could not open connection window: {err:#}");
                None
            }
        }
    }

    fn new(
        app: Entity<AppState>,
        parcel: Parcel,
        owner: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let page = cx.new(|cx| {
            let mut page = LinkPage::unpack(app.clone(), parcel, window, cx);
            page.outside();
            page
        });
        let subscriptions = vec![
            cx.subscribe_in(&page, window, Self::heard),
            // 改名
            cx.observe_in(&app, window, |this, app, window, cx| {
                let name = this.page.read(cx).to().name(app.read(cx));
                this.set_title(name, window);
            }),
        ];
        // 任务栏、Alt+F4 关的也先问一句
        let shutting = page.downgrade();
        let pages = &mut cx.default_global::<Pages>().0;
        pages.retain(|(_, page)| page.upgrade().is_some());
        pages.push((window.window_handle(), shutting.clone()));
        window.on_window_should_close(cx, move |window, cx| {
            shutting
                .update(cx, |page, cx| page.close(window, cx))
                .is_err()
        });
        let mut this = Self {
            titled: SharedString::default(),
            page,
            owner,
            _subscriptions: subscriptions,
        };
        let name = this.page.read(cx).to().name(app.read(cx));
        this.set_title(name, window);
        this
    }

    fn set_title(&mut self, name: SharedString, window: &mut Window) {
        if self.titled != name {
            window.set_window_title(&name);
            self.titled = name;
        }
    }

    fn heard(
        &mut self,
        page: &Entity<LinkPage>,
        event: &LinkEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            LinkEvent::Changed | LinkEvent::Full(_) => cx.notify(),
            LinkEvent::Closed => {
                let (owner, to) = (self.owner.clone(), page.read(cx).to().clone());
                cx.defer(move |cx| {
                    owner.update(cx, |ws, cx| ws.link_closed(&to, cx)).ok();
                });
                window.remove_window();
            }
            LinkEvent::Move => self.dock(window, cx),
        }
    }

    /// 移回主窗口。
    fn dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parcel = self.page.update(cx, |page, cx| page.pack(window, cx));
        let (owner, handle) = (self.owner.clone(), window.window_handle());
        let to = self.page.read(cx).to().clone();
        cx.defer(move |cx| {
            let all = crate::windows::all(cx);
            // 原来的窗口藏起来了的，移到看得见的那个里
            let shown = |ws: &WeakEntity<Workspace>| {
                (ws.upgrade()).is_some_and(|ws| !ws.read(cx).is_parked())
            };
            let home = (all.into_iter())
                .find(|open| open.workspace == owner && shown(&open.workspace));
            let Some(open) = home.or_else(|| crate::windows::front(cx)) else {
                return;
            };
            if open.workspace != owner {
                owner.update(cx, |ws, cx| ws.link_closed(&to, cx)).ok();
            }
            crate::windows::on(&open, cx, |ws, window, cx| {
                window.activate_window();
                ws.dock_link(parcel, window, cx);
            });
            // 桌面已经挪过去了，再关这个窗口
            handle
                .update(cx, |_, window, _| window.remove_window())
                .ok();
        });
    }
}

/// 提到前面。
pub(crate) fn raise(handle: AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| {
        handle
            .update(cx, |_, window, _| window.activate_window())
            .ok();
    });
}

/// 断开、关掉窗口，会丢东西的先问。
pub(crate) fn close(handle: AnyWindowHandle, cx: &mut App) {
    with_page(handle, cx, |page, window, cx| {
        window.activate_window();
        page.close(window, cx);
    });
}

/// 主机没了：不问，直接关。
pub(crate) fn shut(handle: AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| {
        handle
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    });
}

fn with_page(
    handle: AnyWindowHandle,
    cx: &mut App,
    act: impl FnOnce(&mut LinkPage, &mut Window, &mut Context<LinkPage>) + 'static,
) {
    let page = cx.try_global::<Pages>().and_then(|pages| {
        let mut all = pages.0.iter();
        all.find(|(at, _)| *at == handle)
            .map(|(_, page)| page.clone())
    });
    cx.defer(move |cx| {
        let Some(page) = page.and_then(|page| page.upgrade()) else {
            return;
        };
        handle
            .update(cx, |_, window, cx| {
                page.update(cx, |page, cx| act(page, window, cx))
            })
            .ok();
    });
}

/// 开着的窗口和里面的页。
#[derive(Default)]
struct Pages(Vec<(AnyWindowHandle, WeakEntity<LinkPage>)>);

impl Global for Pages {}

impl Render for LinkWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, fg) = (theme.background, theme.foreground);
        let full = self.page.read(cx).is_full();
        let shutting = self.page.downgrade();
        let bar = (!full).then(|| {
            let head = self.page.update(cx, |page, cx| page.render_head(cx));
            TitleBar::new()
                .h(px(TITLE_HEIGHT))
                .pl(px(16.))
                // Linux 上自己画的关闭按钮不经 `on_window_should_close`
                .on_close_window(move |_, window, cx| {
                    shutting.update(cx, |page, cx| page.close(window, cx)).ok();
                })
                .child(h_flex().flex_1().min_w_0().pr(px(8.)).child(head))
        });
        v_flex()
            .size_full()
            .bg(bg)
            .text_color(fg)
            .children(bar)
            .child(div().flex_1().min_h_0().child(self.page.clone()))
    }
}
