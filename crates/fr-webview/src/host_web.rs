//! 主机的 127.0.0.1 上开着的网页（插件的页面、插件连接的画面）：本机的直接开，别的主机的先把端口转过来，不看了
//! （这个视图丢掉）就停。

use fr_core::i18n::tr;
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::port_forward::Held;
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

use crate::WebView;

pub struct HostWeb {
    app: Entity<AppState>,
    /// 哪台主机（设备键）
    host: String,
    port: u16,
    /// 以 `/` 开头
    path: String,
    view: Entity<WebView>,
    /// 别的主机上的：转过来的端口
    held: Option<Held>,
}

impl HostWeb {
    /// `space` 一样的共用 Cookie、存储（见 [`WebView::live`]）；`setup` 是网页视图的几样设置。
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        app: &Entity<AppState>,
        host: &str,
        (port, path): (u16, &str),
        space: &str,
        setup: impl FnOnce(WebView) -> WebView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (asking, opening) = (cx.weak_entity(), cx.weak_entity());
        let ask = move |_: &mut Window, cx: &mut App| {
            let url = asking.update(cx, |this, cx| this.url(true, cx));
            url.unwrap_or_else(|err| Task::ready(Err(err.to_string())))
        };
        let outside = move |window: &mut Window, cx: &mut App| {
            (opening.update(cx, |this, cx| this.open_outside(window, cx))).ok();
        };
        let view =
            cx.new(|cx| setup(WebView::live(space, ask, window, cx).on_open_outside(outside)));
        Self {
            app: app.clone(),
            host: host.to_string(),
            port,
            path: path.to_string(),
            view,
            held: None,
        }
    }

    /// 开的就是这一页。
    pub fn same(&self, port: u16, path: &str) -> bool {
        self.port == port && self.path == path
    }

    /// 网页的地址。`fresh`：另转一条，不用转着的那条（它可能断了）。
    fn url(&mut self, fresh: bool, cx: &mut Context<Self>) -> Task<Result<String, String>> {
        let (port, path) = (self.port, self.path.clone());
        let url = move |port: u16| format!("http://127.0.0.1:{port}{path}");
        if self.host == LOCAL {
            return Task::ready(Ok(url(port)));
        }
        if let Some(held) = self.held.as_ref().filter(|_| !fresh) {
            return Task::ready(Ok(url(held.local)));
        }
        let forward = fr_ui::port_forward::hold(&self.app, &self.host, port, cx);
        cx.spawn(async move |this, cx| {
            let held = forward.await?;
            let local = held.local;
            if this.update(cx, |this, _| this.held = Some(held)).is_err() {
                return Err(tr("主机未连接").to_string());
            }
            Ok(url(local))
        })
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.view.update(cx, |view, cx| view.reload(cx));
    }

    /// 贴着圆角框的边放时，画之前给圆角。
    pub fn set_corners(&mut self, corners: Corners<Pixels>, cx: &mut Context<Self>) {
        self.view.update(cx, |view, _| view.set_corners(corners));
    }

    /// 在系统的浏览器里打开。
    pub fn open_outside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url(false, cx);
        cx.spawn_in(window, async move |_, cx| {
            let url = url.await;
            cx.update(|window, cx| match url {
                Ok(url) => fr_ui::shell::report(fr_ui::shell::open_link(&url), window, cx),
                Err(err) => window.push_notification(fr_ui::failure::from_text(&err), cx),
            })
            .ok();
        })
        .detach();
    }
}

impl Focusable for HostWeb {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view.focus_handle(cx)
    }
}

impl Render for HostWeb {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.view.clone()
    }
}
