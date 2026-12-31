//! Windows 以外没有这个控件。这里只为了 [`crate::view`] 不分平台写。

use std::convert::Infallible;
use std::rc::Rc;

use fr_ui::win::Hwnd;
use fr_webview::layout::Frame;
use fr_webview::stage::Native;
use gpui_kit::{Pixels, Point, RenderImage};

use super::{Event, Plan};

pub(crate) fn installed() -> bool {
    false
}

pub struct Control(Infallible);

impl Control {
    pub(crate) fn open(_: Hwnd, _: Plan, _: Rc<dyn Fn(Event)>) -> Result<Control, String> {
        Err(String::new())
    }

    pub(crate) fn adopt(&self, _: Hwnd, _: Rc<dyn Fn(Event)>) {
        match self.0 {}
    }

    pub(crate) fn set_full(&self, _: bool) {
        match self.0 {}
    }

    pub(crate) fn set_fixed(&self, _: Option<(i32, i32)>) {
        match self.0 {}
    }

    pub(crate) fn has_focus(&self) -> bool {
        match self.0 {}
    }

    pub(crate) fn focus(&self) {
        match self.0 {}
    }

    pub(crate) fn leave(&self) {
        match self.0 {}
    }
}

impl Native for Control {
    fn belongs_to(&self, _: Hwnd) -> bool {
        match self.0 {}
    }

    fn place(&self, _: &Frame, _: f32) {
        match self.0 {}
    }

    fn show(&self) {
        match self.0 {}
    }

    fn hide(&self) {
        match self.0 {}
    }

    fn is_shown(&self) -> bool {
        match self.0 {}
    }

    fn picture(&self) -> Box<dyn FnOnce() -> Option<RenderImage> + Send> {
        match self.0 {}
    }

    fn pointer(&self) -> Option<Point<Pixels>> {
        match self.0 {}
    }
}
