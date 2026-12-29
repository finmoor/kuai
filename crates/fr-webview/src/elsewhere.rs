//! Windows 以外：不嵌网页（Wayland 下放不了子窗口，WebKitGTK 太大），界面上给「在浏览器中打开」。
//! 这里只为了 [`crate::view`] 不分平台写。

use std::convert::Infallible;
use std::rc::Rc;

use fr_ui::win::Hwnd;
use gpui_kit::{Pixels, Point, RenderImage, Rgba, SharedString};

use super::{Enter, Event, Setup};
use crate::layout::Frame;
use crate::policy::Access;

pub(crate) fn installed() -> bool {
    false
}

pub(crate) fn tabbing() -> Option<Enter> {
    None
}

pub(crate) struct Page(Infallible);

impl Page {
    pub(crate) async fn open(_: Hwnd, _: Setup, _: Rc<dyn Fn(Event)>) -> Result<Page, String> {
        Err(String::new())
    }

    pub(crate) fn show_html(&self, _: String) -> Result<(), String> {
        match self.0 {}
    }

    pub(crate) fn show_url(&self, _: &str, _: Access) -> Result<(), String> {
        match self.0 {}
    }

    pub(crate) fn reload(&self) {
        match self.0 {}
    }

    pub(crate) fn go(&self, _: bool) -> bool {
        match self.0 {}
    }

    pub(crate) fn find(&self) -> bool {
        match self.0 {}
    }

    pub(crate) fn scroll_to(&self, _: &str) {
        match self.0 {}
    }

    pub(crate) fn press_ctrl(&self, _: &str) {
        match self.0 {}
    }

    pub(crate) fn ask_reached(&self, _: &[SharedString]) {
        match self.0 {}
    }

    pub(crate) fn belongs_to(&self, _: Hwnd) -> bool {
        match self.0 {}
    }

    pub(crate) fn place(&self, _: &Frame, _: f32) {
        match self.0 {}
    }

    pub(crate) fn show(&self) {
        match self.0 {}
    }

    pub(crate) fn hide(&self) {
        match self.0 {}
    }

    pub(crate) fn is_shown(&self) -> bool {
        match self.0 {}
    }

    pub(crate) fn sleep(&self) {
        match self.0 {}
    }

    pub(crate) fn wake(&self) {
        match self.0 {}
    }

    pub(crate) fn moved(&self) {
        match self.0 {}
    }

    pub(crate) fn picture(&self) -> impl FnOnce() -> Option<RenderImage> + Send + 'static {
        || None
    }

    pub(crate) fn pointer(&self) -> Option<Point<Pixels>> {
        match self.0 {}
    }

    pub(crate) fn set_dark(&self, _: bool) {
        match self.0 {}
    }

    pub(crate) fn set_ground(&self, _: Rgba) {
        match self.0 {}
    }

    pub(crate) fn set_zoom(&self, _: f32) {
        match self.0 {}
    }

    pub(crate) fn has_focus(&self) -> bool {
        match self.0 {}
    }

    pub(crate) fn focus(&self, _: Enter) {
        match self.0 {}
    }

    pub(crate) fn leave(&self) {
        match self.0 {}
    }
}
