//! 通知区图标的菜单：系统的弹出菜单（键盘、点外面关掉、多个屏幕这些照系统的），每一行自己画，颜色、圆角、
//! 开关和 Kuai 的一样，跟着系统的浅色深色。
//!
//! 每一行交给系统的数据开头是一份给读屏软件的文字（`MSAAMENUINFO`）：自己画的行系统不知道写了什么。

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateFontIndirectW, CreateSolidBrush, DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, DeleteObject, DrawTextW, ExcludeClipRect, GetDC, GetTextExtentPoint32W,
    GetTextFaceW, HBRUSH, HDC, HFONT, HGDIOBJ, LOGFONTW, ReleaseDC, SRCCOPY, SelectObject,
    SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_SELECTED};
use windows_sys::Win32::UI::HiDpi::{GetSystemMetricsForDpi, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, EnumThreadWindows, GetClassNameW, HMENU, MENUINFO,
    MF_DISABLED, MF_ENABLED, MF_OWNERDRAW, MF_POPUP, MIM_APPLYTOSUBMENUS, MIM_BACKGROUND,
    NONCLIENTMETRICSW, SM_CXMENUCHECK, SPI_GETNONCLIENTMETRICS, SetMenuInfo, TPM_BOTTOMALIGN,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
};

use super::icon::{Canvas, Color, Icon, Shape, logo};

/// 图标字体里的字（Windows 11 的 Segoe Fluent Icons、10 的 Segoe MDL2 Assets 编号一样）。
pub mod glyph {
    pub const GLOBE: char = '\u{E774}';
    pub const SUN: char = '\u{E706}';
    pub const MOON: char = '\u{E708}';
    pub const PAGE: char = '\u{E8A5}';
    pub const RESTART: char = '\u{E72C}';
    pub const POWER: char = '\u{E7E8}';
    pub const MORE: char = '\u{E76C}';
}

/// 一行前面画什么。
#[derive(Clone, Copy)]
pub enum Mark {
    Glyph(char),
    Logo,
    Dot(Color),
}

/// 菜单里的一行。`id` 是点了它返回的编号，不能是 0。
pub enum Row {
    /// 顶上：标志、名称，下面一行小字
    Head {
        title: String,
        note: String,
    },
    /// 一行小字，点不了
    Note(String),
    Rule,
    /// 最上面、最下面空的一点
    Gap,
    Item {
        id: usize,
        mark: Mark,
        text: String,
        /// 左键点图标做的就是它
        main: bool,
        danger: bool,
        /// 右边一个开关
        switch: Option<bool>,
    },
    More {
        mark: Mark,
        text: String,
        rows: Vec<Row>,
    },
}

impl Row {
    fn text(&self) -> String {
        match self {
            Row::Head { title, note } => format!("{title}，{note}"),
            Row::Note(text) | Row::Item { text, .. } | Row::More { text, .. } => text.clone(),
            Row::Rule | Row::Gap => String::new(),
        }
    }

    fn enabled(&self) -> bool {
        matches!(self, Row::Item { .. } | Row::More { .. })
    }
}

struct Colors {
    back: Color,
    text: Color,
    dim: Color,
    hover: (Color, f32),
    line: (Color, f32),
    accent: Color,
    off: (Color, f32),
    danger: Color,
}

/// 和 Kuai 的弹出层同一套颜色（见 `web/src/styles.css`）。
const LIGHT: Colors = Colors {
    back: 0xffffff,
    text: 0x1c1b19,
    dim: 0x626059,
    hover: (0x282216, 0.065),
    line: (0x282216, 0.15),
    accent: 0x6648d4,
    off: (0x282216, 0.28),
    danger: 0xb52f27,
};
const DARK: Colors = Colors {
    back: 0x2e2d2a,
    text: 0xecebe7,
    dim: 0x9d9b93,
    hover: (0xfffaf0, 0.075),
    line: (0xfffaf0, 0.12),
    accent: 0x7c62dd,
    off: (0xfffaf0, 0.28),
    danger: 0xf68e87,
};

/// 画一个菜单要用的字体、图标、尺寸，照它出现的那块屏幕的缩放。
struct Kit {
    scale: f32,
    colors: &'static Colors,
    text: Font,
    strong: Font,
    small: Font,
    glyphs: Font,
    logo: Option<Icon>,
    back: HBRUSH,
    /// 系统给自己画的行也留出打勾的那一栏，量宽度时减掉
    check: i32,
}

struct Font(HFONT);

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: 自己建的，只释放一次
        unsafe { DeleteObject(self.0 as HGDIOBJ) };
    }
}

impl Drop for Kit {
    fn drop(&mut self) {
        // SAFETY: 同上；菜单已经收了，没人在用
        unsafe { DeleteObject(self.back as HGDIOBJ) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// GDI 的颜色是反过来的（`0x00BBGGRR`）。
fn gdi(color: Color) -> u32 {
    ((color & 0xff) << 16) | (color & 0xff00) | (color >> 16)
}

impl Kit {
    fn new(dpi: u32, dark: bool) -> Kit {
        // SAFETY: 全零是合法初值，大小照实填；拿不到时用默认的字体
        let base = unsafe {
            let mut metrics: NONCLIENTMETRICSW = std::mem::zeroed();
            metrics.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
            SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS,
                metrics.cbSize,
                (&raw mut metrics).cast(),
                0,
                dpi,
            );
            metrics.lfMenuFont
        };
        let scale = dpi as f32 / 96.;
        let size = |points: f32| -(points * dpi as f32 / 72.).round() as i32;
        let make = |change: &dyn Fn(&mut LOGFONTW)| {
            let mut font = base;
            change(&mut font);
            // SAFETY: 结构体填好了
            Font(unsafe { CreateFontIndirectW(&font) })
        };
        let named = |font: &mut LOGFONTW, name: &str| {
            font.lfFaceName = [0; 32];
            for (to, from) in font.lfFaceName.iter_mut().zip(wide(name)) {
                *to = from;
            }
            font.lfHeight = size(12.);
            font.lfWeight = 400;
        };
        let fluent = make(&|font| named(font, "Segoe Fluent Icons"));
        let glyphs = match face(&fluent) == "Segoe Fluent Icons" {
            true => fluent,
            false => make(&|font| named(font, "Segoe MDL2 Assets")),
        };
        let colors = if dark { &DARK } else { &LIGHT };
        Kit {
            scale,
            colors,
            text: make(&|font| font.lfHeight = size(9.5)),
            strong: make(&|font| {
                font.lfHeight = size(10.);
                font.lfWeight = 600;
            }),
            small: make(&|font| font.lfHeight = size(8.75)),
            glyphs,
            logo: logo((30. * scale).round() as i32),
            // SAFETY: 没有参数要求
            back: unsafe { CreateSolidBrush(gdi(colors.back)) },
            check: unsafe { GetSystemMetricsForDpi(SM_CXMENUCHECK, dpi) },
        }
    }

    fn px(&self, value: f32) -> i32 {
        (value * self.scale).round() as i32
    }

    /// 一行多宽、多高。
    fn measure(&self, row: &Row) -> (i32, i32) {
        let width = |font: &Font, text: &str| text_width(font, text);
        let (w, h) = match row {
            Row::Head { title, note } => {
                let text = width(&self.strong, title).max(width(&self.small, note));
                (text + self.px(54. + 18.), self.px(56.))
            }
            Row::Note(text) => (width(&self.small, text) + self.px(32.), self.px(25.)),
            Row::Rule => (0, self.px(9.)),
            Row::Gap => (0, self.px(4.)),
            Row::Item { text, switch, .. } => {
                let more = if switch.is_some() { 60. } else { 18. };
                (width(&self.text, text) + self.px(42. + more), self.px(33.))
            }
            Row::More { text, .. } => (width(&self.text, text) + self.px(42. + 34.), self.px(33.)),
        };
        (w.max(self.px(216.)), h)
    }

    /// 画一行，`hot` 是鼠标、键盘停在它上面。
    fn draw(&self, row: &Row, canvas: &mut Canvas, hot: bool) {
        let (w, h) = (canvas.w, canvas.h);
        let colors = self.colors;
        canvas.fill(colors.back);
        let s = self.scale;
        if hot && row.enabled() {
            let shape = Shape {
                x: 5. * s,
                y: s,
                w: w as f32 - 10. * s,
                h: h as f32 - 2. * s,
                r: 6. * s,
            };
            canvas.draw(shape, colors.hover.0, colors.hover.1);
        }
        match row {
            Row::Gap => {}
            Row::Head { title, note } => {
                let size = self.px(30.);
                if let Some(logo) = &self.logo {
                    canvas.icon(logo.0, self.px(15.), (h - size) / 2, size);
                }
                let x = self.px(54.);
                let (mid, line) = (h / 2, self.px(20.));
                self.write(
                    canvas,
                    &self.strong,
                    colors.text,
                    title,
                    (x, mid - line, w),
                    line,
                );
                self.write(canvas, &self.small, colors.dim, note, (x, mid, w), line);
            }
            Row::Note(text) => {
                self.write(
                    canvas,
                    &self.small,
                    colors.dim,
                    text,
                    (self.px(16.), 0, w),
                    h,
                );
            }
            Row::Rule => {
                let line = Shape {
                    x: 12. * s,
                    y: (h as f32 / 2.).floor(),
                    w: w as f32 - 24. * s,
                    h: s.round().max(1.),
                    r: 0.,
                };
                canvas.draw(line, colors.line.0, colors.line.1);
            }
            Row::Item {
                mark,
                text,
                main,
                danger,
                switch,
                ..
            } => {
                let color = if *danger { colors.danger } else { colors.text };
                self.mark(canvas, *mark, if *danger { color } else { colors.dim });
                let font = if *main { &self.strong } else { &self.text };
                self.write(canvas, font, color, text, (self.px(42.), 0, w), h);
                if let Some(on) = switch {
                    self.switch(canvas, *on);
                }
            }
            Row::More { mark, text, .. } => {
                self.mark(canvas, *mark, colors.dim);
                self.write(
                    canvas,
                    &self.text,
                    colors.text,
                    text,
                    (self.px(42.), 0, w),
                    h,
                );
                let at = RECT {
                    left: w - self.px(32.),
                    top: 0,
                    right: w - self.px(10.),
                    bottom: h,
                };
                self.glyph(canvas, glyph::MORE, colors.dim, at);
            }
        }
    }

    fn mark(&self, canvas: &mut Canvas, mark: Mark, color: Color) {
        let (h, size) = (canvas.h, self.px(17.));
        let left = self.px(16.);
        match mark {
            Mark::Glyph(glyph) => {
                let at = RECT {
                    left: left - self.px(3.),
                    top: 0,
                    right: left + size + self.px(3.),
                    bottom: h,
                };
                self.glyph(canvas, glyph, color, at);
            }
            Mark::Logo => {
                if let Some(logo) = logo(size) {
                    canvas.icon(logo.0, left, (h - size) / 2, size);
                }
            }
            Mark::Dot(color) => {
                let at = Shape::dot(
                    left as f32 + size as f32 / 2.,
                    h as f32 / 2.,
                    4. * self.scale,
                );
                canvas.draw(at, color, 1.);
            }
        }
    }

    fn switch(&self, canvas: &mut Canvas, on: bool) {
        let s = self.scale;
        let (w, h) = (30. * s, 17. * s);
        let body = Shape {
            x: canvas.w as f32 - w - 16. * s,
            y: ((canvas.h as f32 - h) / 2.).round(),
            w,
            h,
            r: h / 2.,
        };
        let (color, alpha) = match on {
            true => (self.colors.accent, 1.),
            false => self.colors.off,
        };
        canvas.draw(body, color, alpha);
        let r = h / 2. - 2.5 * s;
        let x = match on {
            true => body.x + w - h / 2.,
            false => body.x + h / 2.,
        };
        canvas.draw(Shape::dot(x, body.y + h / 2., r), 0xffffff, 1.);
    }

    fn glyph(&self, canvas: &Canvas, glyph: char, color: Color, at: RECT) {
        let format = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
        put(
            canvas.dc,
            &self.glyphs,
            color,
            &glyph.to_string(),
            at,
            format,
        );
    }

    /// 从 (`x`, `y`) 起写一行字，到 `right` 为止，在 `line` 高的一条里上下居中。
    fn write(
        &self,
        canvas: &Canvas,
        font: &Font,
        color: Color,
        text: &str,
        (x, y, right): (i32, i32, i32),
        line: i32,
    ) {
        let at = RECT {
            left: x,
            top: y,
            right,
            bottom: y + line,
        };
        let format = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
        put(canvas.dc, font, color, text, at, format);
    }
}

fn put(dc: HDC, font: &Font, color: Color, text: &str, mut at: RECT, format: u32) {
    let text = wide(text);
    // SAFETY: 画布、字体都有效；用完换回原来的字体
    unsafe {
        let old = SelectObject(dc, font.0 as HGDIOBJ);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, gdi(color));
        DrawTextW(dc, text.as_ptr(), -1, &mut at, format);
        SelectObject(dc, old);
    }
}

/// 拿一个能量字的画布。
fn on_screen<T>(font: &Font, ask: impl FnOnce(HDC) -> T) -> T {
    // SAFETY: 屏幕的画布用完就还，字体换回去
    unsafe {
        let dc = GetDC(std::ptr::null_mut());
        let old = SelectObject(dc, font.0 as HGDIOBJ);
        let answer = ask(dc);
        SelectObject(dc, old);
        ReleaseDC(std::ptr::null_mut(), dc);
        answer
    }
}

fn text_width(font: &Font, text: &str) -> i32 {
    let text: Vec<u16> = text.encode_utf16().collect();
    on_screen(font, |dc| {
        let mut size = SIZE { cx: 0, cy: 0 };
        // SAFETY: 指针和长度对得上
        unsafe { GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size) };
        size.cx
    })
}

/// 实际用上的是哪个字体：没装的会换成别的。
fn face(font: &Font) -> String {
    on_screen(font, |dc| {
        let mut name = [0u16; 64];
        // SAFETY: 缓冲区的长度照实给
        let len = unsafe { GetTextFaceW(dc, name.len() as i32, name.as_mut_ptr()) };
        String::from_utf16_lossy(&name[..(len.max(1) - 1) as usize])
    })
}

/// 系统的 `MSAAMENUINFO`：读屏软件从自己画的行里认得出文字。
#[repr(C)]
struct Told {
    signature: u32,
    len: u32,
    text: *const u16,
}

const TOLD: u32 = 0xAA0D_F00D;

/// 一行交给系统的数据，见 [`Told`]：它要在最前面。
#[repr(C)]
struct Cell<'a> {
    told: Told,
    _text: Vec<u16>,
    row: &'a Row,
    kit: &'a Kit,
}

/// 在 `at` 弹出菜单，等人点了、关掉了，返回点的那一行的编号。`owner` 是收菜单消息的窗口：它把
/// `WM_MEASUREITEM`、`WM_DRAWITEM` 交给 [`measure`]、[`draw`]。
pub fn pick(owner: HWND, rows: &[Row], at: POINT, dpi: u32, dark: bool) -> Option<usize> {
    let kit = Kit::new(dpi, dark);
    let mut cells = Vec::new();
    let menu = build(rows, &kit, &mut cells)?;
    let info = MENUINFO {
        cbSize: size_of::<MENUINFO>() as u32,
        fMask: MIM_BACKGROUND | MIM_APPLYTOSUBMENUS,
        dwStyle: 0,
        cyMax: 0,
        hbrBack: kit.back,
        dwContextHelpID: 0,
        dwMenuData: 0,
    };
    let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
    // SAFETY: 菜单和它用的数据（`cells`、`kit`）活到它收起来以后
    let picked = unsafe {
        SetMenuInfo(menu, &info);
        let picked = TrackPopupMenuEx(menu, flags, at.x, at.y, owner, std::ptr::null());
        DestroyMenu(menu);
        picked
    };
    (picked != 0).then_some(picked as usize)
}

/// 建一个菜单（子菜单跟着它一起释放）。`cells` 里的一项一个盒子，加新的不会搬动原来的。
fn build<'a>(rows: &'a [Row], kit: &'a Kit, cells: &mut Vec<Box<Cell<'a>>>) -> Option<HMENU> {
    // SAFETY: 没有参数；下面的数据指针指向盒子里，活得比菜单久
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return None;
    }
    for row in std::iter::once(&Row::Gap).chain(rows).chain([&Row::Gap]) {
        let text = wide(&row.text());
        let told = Told {
            signature: TOLD,
            len: text.len() as u32 - 1,
            text: text.as_ptr(),
        };
        let cell = Box::new(Cell {
            told,
            _text: text,
            row,
            kit,
        });
        let data = (&raw const *cell).cast::<u16>();
        cells.push(cell);
        let state = if row.enabled() {
            MF_ENABLED
        } else {
            MF_DISABLED
        };
        let (flags, id) = match row {
            Row::Item { id, .. } => (state, *id),
            Row::More { rows, .. } => match build(rows, kit, cells) {
                Some(sub) => (state | MF_POPUP, sub as usize),
                None => (MF_DISABLED, 0),
            },
            _ => (state, 0),
        };
        // SAFETY: 同上
        unsafe { AppendMenuW(menu, flags | MF_OWNERDRAW, id, data) };
    }
    Some(menu)
}

/// 处理菜单的 `WM_MEASUREITEM`。
///
/// # Safety
/// `asked` 是系统给的，里面的数据是 [`build`] 放的。
pub unsafe fn measure(asked: *mut MEASUREITEMSTRUCT) {
    // SAFETY: 见上
    unsafe {
        let cell = &*((*asked).itemData as *const Cell);
        let (w, h) = cell.kit.measure(cell.row);
        (*asked).itemWidth = (w - cell.kit.check).max(1) as u32;
        (*asked).itemHeight = h as u32;
    }
}

/// 处理菜单的 `WM_DRAWITEM`。
///
/// # Safety
/// 同 [`measure`]。
pub unsafe fn draw(asked: *const DRAWITEMSTRUCT) {
    // SAFETY: 见上
    unsafe {
        let asked = &*asked;
        let cell = &*(asked.itemData as *const Cell);
        let at = asked.rcItem;
        let (w, h) = (at.right - at.left, at.bottom - at.top);
        let Some(mut canvas) = Canvas::new(w, h) else {
            return;
        };
        round(cell.kit.colors);
        let hot = asked.itemState & ODS_SELECTED != 0;
        cell.kit.draw(cell.row, &mut canvas, hot);
        BitBlt(asked.hDC, at.left, at.top, w, h, canvas.dc, 0, 0, SRCCOPY);
        // 系统接着要在有子菜单的行上画它的箭头：不让它画，我们画过了
        ExcludeClipRect(asked.hDC, at.left, at.top, at.right, at.bottom);
    }
}

/// 开着的几层菜单都加上圆角、描边：指定了底色的菜单系统不当成新样式的，画出来是方的。Windows 10 没有这两
/// 样，照旧。
fn round(colors: &Colors) {
    unsafe extern "system" fn each(window: HWND, border: LPARAM) -> i32 {
        let mut name = [0u16; 16];
        // SAFETY: 缓冲区的长度照实给；窗口是系统列给我们的
        unsafe {
            let len = GetClassNameW(window, name.as_mut_ptr(), name.len() as i32);
            if String::from_utf16_lossy(&name[..len.max(0) as usize]) == "#32768" {
                let border = border as u32;
                for (what, value) in [
                    (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND as u32),
                    (DWMWA_BORDER_COLOR, border),
                ] {
                    DwmSetWindowAttribute(window, what as u32, (&raw const value).cast(), 4);
                }
            }
        }
        1
    }
    let (color, part) = colors.line;
    let mixed = |shift: u32| {
        let (top, low) = ((color >> shift) & 0xff, (colors.back >> shift) & 0xff);
        ((top as f32 * part + low as f32 * (1. - part)).round() as u32) << shift
    };
    let border = gdi(mixed(0) | mixed(8) | mixed(16));
    // SAFETY: 回调只在这一句里用
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), border as LPARAM) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把一个菜单画成图看样子：`cargo test -p kuaid 菜单画成图 -- --ignored`，存在 `target/tmp`。
    #[test]
    #[ignore = "看样子用"]
    fn 菜单画成图() {
        let tmp = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        for (name, rows) in super::super::ui::samples() {
            for dark in [false, true] {
                let kit = Kit::new(144, dark);
                let sizes: Vec<(i32, i32)> = rows.iter().map(|row| kit.measure(row)).collect();
                let w = sizes.iter().map(|size| size.0).max().unwrap();
                let h: i32 = sizes.iter().map(|size| size.1).sum();
                let mut all = Vec::new();
                for (at, (row, size)) in rows.iter().zip(&sizes).enumerate() {
                    let mut canvas = Canvas::new(w, size.1).unwrap();
                    kit.draw(row, &mut canvas, at == 3);
                    all.extend(canvas.bytes());
                }
                let mut file = b"BM".to_vec();
                file.extend(((54 + all.len()) as u32).to_le_bytes());
                file.extend([0, 0, 0, 0, 54, 0, 0, 0, 40, 0, 0, 0]);
                file.extend(w.to_le_bytes());
                file.extend((-h).to_le_bytes());
                file.extend([1, 0, 32, 0]);
                file.extend([0; 24]);
                file.extend(all);
                let theme = if dark { "dark" } else { "light" };
                std::fs::write(tmp.join(format!("tray-{name}-{theme}.bmp")), file).unwrap();
            }
        }
    }

    #[test]
    fn 量得出每一行_字越长越宽_都画得出来() {
        for (dpi, dark) in [(96, false), (144, true)] {
            let kit = Kit::new(dpi, dark);
            let item = |text: &str| Row::Item {
                id: 1,
                mark: Mark::Glyph(glyph::MOON),
                text: text.into(),
                main: false,
                danger: false,
                switch: Some(true),
            };
            let (short, tall) = kit.measure(&item("a"));
            let (long, _) = kit.measure(&item(&"很长的一行".repeat(10)));
            assert!(long > short && tall > 0);
            let mut canvas = Canvas::new(short, tall).unwrap();
            kit.draw(&item("a"), &mut canvas, true);
        }
    }
}
