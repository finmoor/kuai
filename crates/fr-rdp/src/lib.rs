//! 远程桌面（RDP）：在 Kuai 里显示一台 Windows 的桌面。Windows 上嵌系统自己的远程桌面控件，`mstsc.exe` 用的
//! 就是它，画面、按键、声音、剪贴板都是它的；别的系统没有（[`available`]），用「远程桌面」插件。
//!
//! # 用法
//!
//! ```ignore
//! let desktop = cx.new(|cx| Desktop::new(window, cx));
//! cx.subscribe(&desktop, |this, _, event, cx| match event { DesktopEvent::Up => …, … });
//! desktop.update(cx, |desktop, cx| desktop.connect(Plan { server, port, user, password, … }, cx));
//!
//! div().size_full().child(desktop.clone())
//! ```
//!
//! - 画出来、有了大小才真的连：分辨率照它占的那块定，以后跟着变。
//! - 连着时不画了只是藏起来，不断开；丢掉这个视图才断开。
//! - 它是系统的子窗口，压在 GPUI 画的东西上面，被盖住时怎么办同网页（见 [`fr_webview::stage`]）。「正在连接」
//!   「已断开」这些由用它的那一页盖在上面画，盖的要挡鼠标（`.occlude()`）。
//! - 不管密码、不管怎么连过去：地址多半是本机转发的端口，直接连的要先核对证书（[`fr_core::rdp`]）。
//! - 换到别的窗口用 [`Desktop::take`]、[`Desktop::adopt`]，连接不断。

#[cfg(windows)]
mod com;
#[cfg_attr(windows, path = "control.rs")]
#[cfg_attr(not(windows), path = "elsewhere.rs")]
mod imp;
mod reason;
mod view;

use gpui_kit::{Pixels, Point};

pub use reason::End;
pub use view::{Desktop, DesktopEvent, Live};

/// 这台电脑上有没有系统的远程桌面控件。
pub fn available() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(imp::installed)
}

/// 连哪、用什么账号、怎么显示。
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub server: String,
    pub port: u16,
    /// 直接连的那台主机，不是转发的：断线了控件自己重连
    pub direct: bool,
    /// `用户名` 或 `域\用户名`
    pub user: String,
    pub password: String,
    /// 全屏顶栏上写的名字
    pub title: String,
    pub look: Look,
}

/// 显示、共享的几样设定。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// 固定的分辨率；没有的是跟着窗口
    pub fixed: Option<(i32, i32)>,
    /// 铺满所有显示器（连接时定，改了要重连）
    pub all_monitors: bool,
    /// 共享本机的磁盘（连接时定，改了要重连）
    pub drives: bool,
}

/// 控件报的事。
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug)]
pub(crate) enum Event {
    /// 桌面出来了
    Up,
    Down(End),
    /// 断线了，控件自己在重连
    Again,
    /// 远程那边要进、出全屏（按了 Ctrl+Alt+Break）
    Full(bool),
    /// 焦点进了桌面；用鼠标点进来的附位置
    Focused(Option<Point<Pixels>>),
    /// 按 Ctrl+Alt+← →，焦点要出来
    Released,
}
