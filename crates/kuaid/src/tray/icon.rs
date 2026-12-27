//! 自己画的一小块（菜单的一行、图标上的圆点）和图标。GDI 画的圆角、圆有锯齿，形状在这里照覆盖了多少
//! 算，字和图标交给 GDI。

use windows_sys::Win32::Foundation::HINSTANCE;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DI_NORMAL, DestroyIcon, DrawIconEx, HICON, ICONINFO, IMAGE_ICON,
    LR_DEFAULTCOLOR, LoadImageW,
};

/// 颜色 `0xRRGGBB`。
pub type Color = u32;

/// 圆角矩形：左上角、宽高、圆角半径。
#[derive(Clone, Copy)]
pub struct Shape {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
}

impl Shape {
    pub fn dot(x: f32, y: f32, r: f32) -> Shape {
        Shape {
            x: x - r,
            y: y - r,
            w: r * 2.,
            h: r * 2.,
            r,
        }
    }

    /// 以 (`x`, `y`) 为中心的像素被盖住多少。
    fn covers(&self, x: f32, y: f32) -> f32 {
        let (half_w, half_h) = (self.w / 2., self.h / 2.);
        let r = self.r.min(half_w).min(half_h);
        let dx = (x - self.x - half_w).abs() - (half_w - r);
        let dy = (y - self.y - half_h).abs() - (half_h - r);
        let far = dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - r;
        (0.5 - far).clamp(0., 1.)
    }
}

/// 一块 32 位的画布，左上角是原点。
pub struct Canvas {
    pub dc: HDC,
    pub w: i32,
    pub h: i32,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
}

impl Canvas {
    /// 全透明的一块。
    pub fn new(w: i32, h: i32) -> Option<Canvas> {
        // SAFETY: 全零是合法初值；高是负的，第一行在最上面
        let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..info.bmiHeader
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: 指针在调用期间有效；建成了 `bits` 指向 w×h 个像素，跟着位图一起释放
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let bitmap = CreateDIBSection(
                dc,
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap as HGDIOBJ);
            Some(Canvas {
                dc,
                w,
                h,
                bitmap,
                old,
                bits: bits.cast(),
            })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: 建的时候要了这么多；先让 GDI 画完
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize)
        }
    }

    #[cfg(test)]
    pub fn bytes(&mut self) -> Vec<u8> {
        (self.pixels().iter())
            .flat_map(|at| at.to_le_bytes())
            .collect()
    }

    pub fn fill(&mut self, color: Color) {
        self.pixels().fill(color | 0xff00_0000);
    }

    /// 画一个形状，`alpha` 是不透明度。画布上原来的按不透明算（`over`），或者连透明度一起盖上去。
    pub fn draw(&mut self, shape: Shape, color: Color, alpha: f32) {
        let (w, h) = (self.w, self.h);
        let left = (shape.x.floor() as i32 - 1).clamp(0, w);
        let right = ((shape.x + shape.w).ceil() as i32 + 1).clamp(0, w);
        let top = (shape.y.floor() as i32 - 1).clamp(0, h);
        let bottom = ((shape.y + shape.h).ceil() as i32 + 1).clamp(0, h);
        let pixels = self.pixels();
        for y in top..bottom {
            for x in left..right {
                let cover = shape.covers(x as f32 + 0.5, y as f32 + 0.5) * alpha;
                if cover > 0. {
                    let at = &mut pixels[(y * w + x) as usize];
                    *at = over(*at, color, cover);
                }
            }
        }
    }

    /// 擦掉一个形状盖住的地方（变透明）。
    pub fn erase(&mut self, shape: Shape) {
        let w = self.w;
        for (index, at) in self.pixels().iter_mut().enumerate() {
            let (x, y) = (index as i32 % w, index as i32 / w);
            let left = 1. - shape.covers(x as f32 + 0.5, y as f32 + 0.5);
            let alpha = ((*at >> 24) as f32 * left).round() as u32;
            *at = (*at & 0x00ff_ffff) | (alpha << 24);
        }
    }

    /// 画一个图标，边长 `size`。
    pub fn icon(&mut self, icon: HICON, x: i32, y: i32, size: i32) {
        // SAFETY: 图标、画布都有效
        unsafe {
            DrawIconEx(
                self.dc,
                x,
                y,
                icon,
                size,
                size,
                0,
                std::ptr::null_mut(),
                DI_NORMAL,
            );
        }
    }

    /// GDI 画上去的颜色乘过不透明度，图标要没乘过的。
    fn straighten(&mut self) {
        for at in self.pixels() {
            let alpha = *at >> 24;
            if alpha == 0 || alpha == 255 {
                continue;
            }
            let part = |shift: u32| (((*at >> shift) & 0xff) * 255 / alpha).min(255) << shift;
            *at = part(0) | part(8) | part(16) | (alpha << 24);
        }
    }

    /// 拿画布上的东西做一个图标。
    fn into_icon(self) -> Option<Icon> {
        // SAFETY: 遮罩只在这里用；有透明度的图标不看它，要有就行
        unsafe {
            let mask = CreateBitmap(self.w, self.h, 1, 1, std::ptr::null());
            let info = ICONINFO {
                fIcon: 1,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: self.bitmap,
            };
            GdiFlush();
            let icon = CreateIconIndirect(&info);
            DeleteObject(mask as HGDIOBJ);
            (!icon.is_null()).then_some(Icon(icon))
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: 都是自己建的，只释放一次
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap as HGDIOBJ);
            DeleteDC(self.dc);
        }
    }
}

/// `under`（`0xAARRGGBB`，颜色没乘过不透明度）上盖一层 `color`。
fn over(under: u32, color: Color, cover: f32) -> u32 {
    let base = (under >> 24) as f32 / 255.;
    let alpha = cover + base * (1. - cover);
    let part = |shift: u32| {
        let (top, low) = ((color >> shift) & 0xff, (under >> shift) & 0xff);
        let mixed = (top as f32 * cover + low as f32 * base * (1. - cover)) / alpha;
        (mixed.round() as u32).min(255) << shift
    };
    part(0) | part(8) | part(16) | (((alpha * 255.).round() as u32).min(255) << 24)
}

/// 一个图标，丢掉就释放。
pub struct Icon(pub HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: 自己建的、没共享的图标，只释放一次
        unsafe { DestroyIcon(self.0) };
    }
}

/// 程序里带的图标（1 号，见 `build.rs`），边长 `size`；没嵌进去的是 None。
pub fn logo(size: i32) -> Option<Icon> {
    // SAFETY: 名字是资源编号；没有 `LR_SHARED`，归我们释放
    let icon = unsafe {
        LoadImageW(
            GetModuleHandleW(std::ptr::null()) as HINSTANCE,
            1 as _,
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
    };
    (!icon.is_null()).then_some(Icon(icon as HICON))
}

/// 通知区的图标：标志，有会话等人处理时右下角一个圆点。
pub fn badged(size: i32, dot: Option<Color>) -> Option<Icon> {
    let logo = logo(size)?;
    let Some(dot) = dot else {
        return Some(logo);
    };
    let mut canvas = Canvas::new(size, size)?;
    canvas.icon(logo.0, 0, 0, size);
    canvas.straighten();
    let (side, r) = (size as f32, size as f32 * 0.25);
    let at = side - r;
    // 四周空一圈，和标志分开
    canvas.erase(Shape::dot(at, at, r + side / 16.));
    canvas.draw(Shape::dot(at, at, r), dot, 1.);
    canvas.into_icon()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 形状盖住多少_边上的算一半() {
        let shape = Shape {
            x: 0.,
            y: 0.,
            w: 20.,
            h: 10.,
            r: 4.,
        };
        assert_eq!(shape.covers(10., 5.), 1.);
        assert_eq!(shape.covers(10., 0.), 0.5);
        assert_eq!(shape.covers(25., 5.), 0.);
        // 圆角外面的角上没有
        assert_eq!(shape.covers(0.3, 0.3), 0.);
        let dot = Shape::dot(8., 8., 4.);
        assert_eq!(dot.covers(8., 8.), 1.);
        assert_eq!(dot.covers(12., 8.), 0.5);
        assert_eq!(dot.covers(11.5, 11.5), 0.);
    }

    #[test]
    fn 盖上去的颜色_底下透明就是它自己_不透明就按比例混() {
        assert_eq!(over(0, 0x123456, 1.), 0xff12_3456);
        assert_eq!(over(0, 0x123456, 0.5), 0x8012_3456);
        assert_eq!(over(0xff00_0000, 0xffffff, 0.5), 0xff80_8080);
        assert_eq!(over(0xffff_ffff, 0, 0.), 0xffff_ffff);
    }

    #[test]
    fn 画布上画一个圆点_中间是它的颜色_角上透明() {
        let mut canvas = Canvas::new(16, 16).unwrap();
        canvas.draw(Shape::dot(8., 8., 6.), 0xf59e0b, 1.);
        let pixels = canvas.pixels();
        assert_eq!(pixels[8 * 16 + 8], 0xfff5_9e0b);
        assert_eq!(pixels[0], 0);
        canvas.erase(Shape::dot(8., 8., 3.));
        assert_eq!(canvas.pixels()[8 * 16 + 8] >> 24, 0);
        assert!(canvas.into_icon().is_some());
    }
}
