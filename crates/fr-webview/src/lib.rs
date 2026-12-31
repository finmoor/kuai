//! 网页视图：在 Kuai 里显示一页网页。Windows 用系统的 WebView2；别的系统不嵌（Wayland 下放不了子窗口，
//! WebKitGTK 太大），写一句说明、给「在浏览器中打开」。
//!
//! # 用法
//!
//! [`WebView`] 是一个视图，建好存着，画的时候放进一个定好大小的框，它占满那个框：
//!
//! ```ignore
//! // 一份 HTML：不跑脚本、不联网
//! let web = cx.new(|cx| WebView::html(html, window, cx));
//!
//! // 本机服务的网页（`http://127.0.0.1:端口/…`）：能跑脚本，只在这个来源里跳
//! let web = cx.new(|cx| {
//!     WebView::live("plugin-notes", move |window, cx| ask_url(window, cx), window, cx)
//!         .on_open_outside(move |window, cx| open_in_browser(window, cx))
//! });
//!
//! div().h(px(240.)).child(web.clone())
//! ```
//!
//! - 画它才打开，不画了马上藏、五分钟后关掉，再画时重新载入（先问一次地址）。连着东西的用
//!   [`WebView::keep_running`]，不停也不关；丢掉这个视图，网页就关了。
//! - 网页在别的主机上时用 [`HostWeb`]：它先把端口转过来，再给本机这头的地址。
//! - 要整块键盘的（远程桌面）用 [`WebView::terminal_keys`]：只留终端里也归 Kuai 的那几个快捷键。
//! - 正在打开、打不开、网页崩了、没装 WebView2，它自己写明、给「重试」和「在浏览器中打开」。有别的显示
//!   办法的先看 [`available`]。
//! - 贴着圆角框的边放时，画之前用 [`WebView::set_corners`] 给圆角：系统的窗口不认 GPUI 的裁剪。
//! - 要跟着看滚到网页里哪一处的（大纲）：[`WebView::follow`] 说看哪几个元素，滚到哪个报
//!   [`WebViewEvent::Reached`]；[`WebView::scroll_to`] 滚过去。
//! - 内容变了：[`WebView::reload`] 重新载入，[`WebView::renew`] 先再问一次地址。Kuai 自己的网页（看 PDF 的那一页）
//!   用 [`WebView::themed`]，它自己的快捷键用 [`WebView::press_ctrl`] 递进去。
//! - 测试里没有真的网页：用 [`pretend`] 定有没有 WebView2。
//!
//! # 盖在上面的浮层
//!
//! 网页是系统的子窗口，永远压在 GPUI 画的东西上面。盖住几块的在网页上挖洞，网页照样活着；整块盖住的
//! （对话框、命令面板）换成一张照片。浮层这边要做的见 [`fr_ui::floating`]：挡鼠标的（`.occlude()`）自动
//! 认；圆角不是主题的 `radius` 的、不挡鼠标的要登记。对话输入框的命令菜单（`fr-chat` 的 `menu.rs`）还没
//! 登记，把网页放进对话时补上。

#[cfg(windows)]
pub mod child;
mod host_web;
pub mod layout;
mod page;
mod policy;
mod script;
pub mod stage;
mod style;
mod support;
mod view;

pub use host_web::HostWeb;
pub use support::{available, data_dir, pretend};
pub use view::{WebView, WebViewEvent};
