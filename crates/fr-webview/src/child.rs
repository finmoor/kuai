//! 装在主窗口里的一个子窗口：摆在哪、什么形状、显示、拍照、焦点。里面放什么由用它的定（网页、远程桌面）。
//!
//! 只和系统打交道，什么时候显示、被盖住了怎么办由 [`crate::stage`] 定；形状怎么算见 [`crate::layout`]。

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::mem::size_of;

use fr_ui::win::Hwnd;
use gpui_kit::{Pixels, Point, RenderImage, point, px};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result};

use crate::layout::{Frame, Rect};

/// 一个子窗口。不管销毁：窗口过程是用它的那边写的。
pub struct Child {
    pub window: HWND,
    parent: Cell<HWND>,
    frame: RefCell<Frame>,
    scale: Cell<f32>,
    shown: Cell<bool>,
}

/// 摆了一次以后和原来不一样的。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Placed {
    pub rescaled: bool,
    /// 里面那一整块（可能有一部分滚在外面）挪了、大小变了
    pub inner: Option<Rect>,
}

impl Child {
    /// 在 `parent` 里建一个藏着的，窗口类 `class` 已经登记过。
    pub fn new(parent: HWND, class: PCWSTR, style: WINDOW_EX_STYLE) -> Result<Child> {
        let window = unsafe {
            CreateWindowExW(
                style,
                class,
                PCWSTR::null(),
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                Some(parent),
                None,
                None,
                None,
            )
        }?;
        Ok(Child {
            window,
            parent: Cell::new(parent),
            frame: RefCell::default(),
            scale: Cell::new(0.),
            shown: Cell::new(false),
        })
    }

    /// 主窗口是不是还是它（界面挪到别的窗口去了就不是）。
    pub fn belongs_to(&self, parent: Hwnd) -> bool {
        self.parent.get().0 as isize == parent.raw()
    }

    pub fn parent(&self) -> HWND {
        self.parent.get()
    }

    /// 换到主窗口 `parent` 里：先藏着，下一帧照那边摆。
    pub fn adopt(&self, parent: Hwnd) {
        let parent = HWND(parent.raw() as *mut c_void);
        self.hide();
        self.leave();
        if let Err(err) = unsafe { SetParent(self.window, Some(parent)) } {
            log::warn!("Could not move child window: {err}");
        }
        self.parent.set(parent);
        // 位置、形状都重新给一遍
        self.frame.take();
        self.scale.set(0.);
    }

    /// 子窗口里的一点，换成主窗口里的逻辑位置。
    pub fn at(&self, x: i32, y: i32) -> Point<Pixels> {
        let area = self.frame.borrow().area;
        self.logical(x + area.left, y + area.top)
    }

    fn logical(&self, x: i32, y: i32) -> Point<Pixels> {
        let scale = self.scale.get().max(0.1);
        point(px(x as f32 / scale), px(y as f32 / scale))
    }

    /// 摆好位置、形状。
    pub fn place(&self, frame: &Frame, scale: f32) -> Placed {
        let before = self.frame.replace(frame.clone());
        let rescaled = self.scale.replace(scale) != scale;
        let window = self.window;
        unsafe {
            if before.area != frame.area {
                let _ = SetWindowPos(
                    window,
                    None,
                    frame.area.left,
                    frame.area.top,
                    frame.area.width(),
                    frame.area.height(),
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
            // 形状不跟着大小变，大小变了要重设
            let sized = (before.area.width(), before.area.height())
                != (frame.area.width(), frame.area.height());
            if sized || before.holes != frame.holes || before.corners != frame.corners {
                SetWindowRgn(window, shape(frame), true);
            }
        }
        Placed {
            rescaled,
            inner: (before.page != frame.page).then_some(frame.page),
        }
    }

    pub fn show(&self) {
        if !self.shown.replace(true) {
            let _ = unsafe { ShowWindow(self.window, SW_SHOWNA) };
        }
    }

    /// 只藏子窗口，里面的照样活着。
    pub fn hide(&self) {
        if self.shown.replace(false) {
            let _ = unsafe { ShowWindow(self.window, SW_HIDE) };
        }
    }

    pub fn is_shown(&self) -> bool {
        self.shown.get()
    }

    /// 现在的样子，在后台线程上拍。拍整个主窗口再裁：洞、圆角外面那些也要。
    pub fn picture(&self) -> impl FnOnce() -> Option<RenderImage> + Send + 'static {
        let (parent, window) = (self.parent.get().0 as isize, self.window.0 as isize);
        move || capture(HWND(parent as *mut c_void), HWND(window as *mut c_void))
    }

    /// 鼠标在它露着的地方时，在主窗口里的位置。
    ///
    /// 自己算，不问系统（`WindowFromPoint`）：它会给主窗口发消息，更新界面时接不了。
    pub fn pointer(&self) -> Option<Point<Pixels>> {
        let mut at = POINT::default();
        unsafe {
            GetCursorPos(&mut at).ok()?;
            ScreenToClient(self.parent.get(), &mut at).ok().ok()?;
        }
        let on = self.shown.get() && self.frame.borrow().shows(at.x, at.y);
        on.then(|| self.logical(at.x, at.y))
    }

    pub fn has_focus(&self) -> bool {
        holds_focus(self.window)
    }

    /// 焦点在它里面的，还给主窗口。
    pub fn leave(&self) {
        if self.has_focus() {
            let _ = unsafe { SetFocus(Some(self.parent.get())) };
        }
    }
}

/// 焦点在 `window` 或者它里面的窗口上。
pub fn holds_focus(window: HWND) -> bool {
    unsafe {
        let focus = GetFocus();
        !focus.is_invalid() && (focus == window || IsChild(window, focus).as_bool())
    }
}

/// 子窗口的形状。整块方的是 None。
fn shape(frame: &Frame) -> Option<HRGN> {
    if frame.holes.is_empty() && frame.corners == [0; 4] {
        return None;
    }
    let (width, height) = (frame.area.width(), frame.area.height());
    unsafe {
        let whole = CreateRectRgn(0, 0, width, height);
        let cut = |piece: HRGN| {
            CombineRgn(Some(whole), Some(whole), Some(piece), RGN_DIFF);
            let _ = DeleteObject(piece.into());
        };
        let [top_left, top_right, bottom_right, bottom_left] = frame.corners;
        // 每个角：方块里去掉圆的那部分，剩下的切掉。圆的外框比坐标多算一格才对称
        for (radius, left, top) in [
            (top_left, 0, 0),
            (top_right, width - top_right, 0),
            (bottom_right, width - bottom_right, height - bottom_right),
            (bottom_left, 0, height - bottom_left),
        ] {
            if radius <= 0 {
                continue;
            }
            let square = CreateRectRgn(left, top, left + radius, top + radius);
            let x = if left == 0 { 0 } else { width - 2 * radius };
            let y = if top == 0 { 0 } else { height - 2 * radius };
            let disc = CreateEllipticRgn(x, y, x + 2 * radius + 1, y + 2 * radius + 1);
            CombineRgn(Some(square), Some(square), Some(disc), RGN_DIFF);
            let _ = DeleteObject(disc.into());
            cut(square);
        }
        for hole in &frame.holes {
            let Rect {
                left,
                top,
                right,
                bottom,
            } = hole.rect;
            cut(match hole.radius {
                0 => CreateRectRgn(left, top, right, bottom),
                radius => {
                    CreateRoundRectRgn(left, top, right + 1, bottom + 1, 2 * radius, 2 * radius)
                }
            });
        }
        Some(whole)
    }
}

/// 拍下主窗口，裁出 `window` 那一块。
fn capture(parent: HWND, window: HWND) -> Option<RenderImage> {
    unsafe {
        let (mut whole, mut part) = (RECT::default(), RECT::default());
        GetWindowRect(parent, &mut whole).ok()?;
        GetWindowRect(window, &mut part).ok()?;
        let (width, height) = (whole.right - whole.left, whole.bottom - whole.top);
        if width <= 0 || height <= 0 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // 负的：从上往下排
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let canvas = CreateCompatibleDC(None);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(canvas), &info, DIB_RGB_COLORS, &mut bits, None, 0);
        let picture = bitmap.ok().and_then(|bitmap| {
            let before = SelectObject(canvas, bitmap.into());
            // 2 = PW_RENDERFULLCONTENT：连系统合成的那些画面一起
            let printed = PrintWindow(parent, canvas, PRINT_WINDOW_FLAGS(2)).as_bool();
            let _ = GdiFlush();
            let picture = printed
                .then(|| {
                    let len = width as usize * height as usize * 4;
                    let pixels = std::slice::from_raw_parts(bits as *const u8, len);
                    crop(pixels, width, &whole, &part)
                })
                .flatten();
            SelectObject(canvas, before);
            let _ = DeleteObject(bitmap.into());
            picture
        });
        let _ = DeleteDC(canvas);
        picture
    }
}

/// `pixels` 是整个窗口的画面（BGRX，每行 `width` 个点）。
fn crop(pixels: &[u8], width: i32, whole: &RECT, part: &RECT) -> Option<RenderImage> {
    let left = part.left.max(whole.left) - whole.left;
    let top = part.top.max(whole.top) - whole.top;
    let right = part.right.min(whole.right) - whole.left;
    let bottom = part.bottom.min(whole.bottom) - whole.top;
    if right <= left || bottom <= top {
        return None;
    }
    let mut out = Vec::with_capacity(((right - left) * (bottom - top) * 4) as usize);
    for y in top..bottom {
        let at = |x: i32| ((y * width + x) * 4) as usize;
        out.extend_from_slice(pixels.get(at(left)..at(right))?);
    }
    // 系统不填透明度
    for pixel in out.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    // GPUI 要的也是 BGRA，不用换
    let image = image::RgbaImage::from_raw((right - left) as u32, (bottom - top) as u32, out)?;
    Some(RenderImage::new([image::Frame::new(image)]))
}
