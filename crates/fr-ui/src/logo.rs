//! 程序、预设的标志（[`logo`]），MCP 服务和技能前面的方块（[`tile`]）。各处都经这里画，颜色才一样：程序用官方
//! 配色，给预设挑过颜色的照挑的。没给用的、休眠的、归档的去掉颜色（[`Logo::plain`]）。

use std::collections::HashMap;
use std::sync::Arc;

use fr_core::program::logo_art;
use fr_front::marks::Mark;
use fr_front::pick::AiSeat;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::{presets, ui};

/// 一个标志，`size` 见方。
#[derive(IntoElement, Clone, PartialEq)]
pub struct Logo {
    icon: SharedString,
    hue: Option<usize>,
    size: f32,
    plain: bool,
}

/// `icon` 是程序表的 `logo`，或者预设挑的图标；`hue` 是预设挑的颜色。
pub fn logo(icon: impl Into<SharedString>, hue: Option<usize>, size: f32) -> Logo {
    Logo {
        icon: icon.into(),
        hue,
        size,
        plain: false,
    }
}

/// 选模型时列的一个的标志。
pub fn seat(seat: &AiSeat, size: f32) -> Logo {
    // 挑过颜色的写着 `hue3`（`fr_front::board::icon_color`）
    let hue = (seat.color.strip_prefix("hue")).and_then(|hue| hue.parse().ok());
    logo(seat.icon.clone(), hue, size)
}

impl Logo {
    /// 去掉颜色；要淡多少由外面定。
    pub fn plain(mut self, plain: bool) -> Self {
        self.plain = plain;
        self
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
}

/// 前面画标志的按钮：按钮自己的图标只有单色的。
pub fn on_button(button: Button, logo: Logo, label: impl Into<SharedString>) -> Button {
    let label = label.into();
    (button.accessibility_label(label.clone())).child(h_flex().gap(px(6.)).child(logo).child(label))
}

/// 前面画标志的菜单项，`body` 是后面的。菜单的图标那一格只画单色的：留着空的，标志画在它上面。
pub fn in_menu<E: IntoElement>(
    logo: Logo,
    body: impl Fn(&mut Window, &mut App) -> E + 'static,
) -> PopupMenuItem {
    PopupMenuItem::element(move |window, cx| {
        let mark = h_flex()
            .absolute()
            .top_0()
            .bottom_0()
            // 图标 0.75，和后面的隔着 0.25
            .left(rems(-1.))
            .w(rems(0.75))
            .justify_center()
            .child(logo.clone());
        h_flex()
            .relative()
            .w_full()
            .child(mark)
            .child(body(window, cx))
    })
    .icon(Icon::empty())
}

fn grey(color: Hsla) -> Hsla {
    Hsla { s: 0., ..color }
}

impl RenderOnce for Logo {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let side = px(self.size);
        let art = (self.hue.is_none()).then(|| logo_art(&self.icon)).flatten();
        if let Some(image) = art.and_then(|svg| picture(&self.icon, svg, self.size, window, cx)) {
            return img(image)
                .size(side)
                .flex_none()
                .grayscale(self.plain)
                .into_any_element();
        }
        let color = presets::color(&self.icon, self.hue, cx);
        presets::icon(&self.icon)
            .size(side)
            .flex_none()
            .text_color(if self.plain { grey(color) } else { color })
            .into_any_element()
    }
}

/// 彩色标志照屏幕上的像素数画好的：小图标缩放着画会糊。
#[derive(Default)]
struct Pictures(HashMap<(SharedString, i32), Option<Arc<RenderImage>>>);

impl Global for Pictures {}

fn picture(
    name: &SharedString,
    svg: &str,
    side: f32,
    window: &Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let side = (side * window.scale_factor()).round().max(1.) as i32;
    let key = (name.clone(), side);
    if let Some(drawn) = cx.default_global::<Pictures>().0.get(&key) {
        return drawn.clone();
    }
    let drawn = rasterize(&cx.svg_renderer(), svg, side);
    cx.default_global::<Pictures>().0.insert(key, drawn.clone());
    drawn
}

fn rasterize(renderer: &SvgRenderer, svg: &str, side: i32) -> Option<Arc<RenderImage>> {
    let tree = renderer.parse_svg(svg.as_bytes()).ok()?;
    let side = size(DevicePixels(side), DevicePixels(side));
    renderer.render_parsed(&tree, SvgSize::ExactSize(side)).ok()
}

/// 服务、技能的方块：自己的标志或名称头一个字，底是同一种颜色淡淡地铺。
pub fn tile(mark: &Mark, size: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let dark = theme.is_dark();
    let own = if dark { &mark.dark } else { &mark.light };
    let own = fr_core::program::hue_of(own).map(|hex| Hsla::from(rgb(hex)));
    let color = own.unwrap_or(theme.foreground);
    let back = match own {
        Some(color) => color.opacity(0.17),
        // 黑白的标志
        None => theme.foreground.opacity(0.09),
    };
    let glyph = match mark.path.is_empty() {
        true => div()
            .text_size(ui::text_px(size * 13. / 28.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(mark.letter.clone())
            .into_any_element(),
        false => {
            let head = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">"#;
            svg()
                .data(format!(r#"{head}<path d="{}"/></svg>"#, mark.path).as_bytes())
                .size(px((size * 15. / 28.).round()))
                .text_color(color)
                .into_any_element()
        }
    };
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 2. / 7.))
        .flex()
        .items_center()
        .justify_center()
        .bg(back)
        .text_color(color)
        .child(glyph)
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use fr_core::program::logo_art;
    use fr_front::pick::AiSeat;
    use gpui_kit::{DevicePixels, TestAppContext, size};

    use super::{rasterize, seat};

    #[gpui_kit::test]
    fn 彩色标志画得出来_有颜色(cx: &mut TestAppContext) {
        let renderer = cx.update(|cx| cx.svg_renderer());
        for name in ["openai", "antigravity"] {
            let image = rasterize(&renderer, logo_art(name).unwrap(), 32).unwrap();
            assert_eq!(image.size(0), size(DevicePixels(32), DevicePixels(32)));
            let pixels = image.as_bytes(0).unwrap();
            let colored = (pixels.as_chunks::<4>().0.iter())
                .filter(|one| one[3] > 200 && one[0].abs_diff(one[2]) > 40)
                .count();
            assert!(colored > 200, "{name} {colored}");
        }
    }

    #[test]
    fn 列着的预设_挑过颜色的照挑的() {
        let of = |color: &str| {
            let own = AiSeat {
                icon: "openai".into(),
                color: color.into(),
                ..AiSeat::default()
            };
            seat(&own, 14.).hue
        };
        assert_eq!((of("hue4"), of("fg"), of("#4d9abf")), (Some(4), None, None));
    }
}
