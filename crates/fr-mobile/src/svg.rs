//! SVG 画成点阵：插件的图标当遮罩上色，插件内容里的 SVG 图片。安卓自己只认 VectorDrawable。

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Tree};

/// 画好的一张图：一个像素四个字节（RGBA，颜色已乘过透明度）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// 单色图标的遮罩：`size` 见方，居中放满，一个像素一个字节（多不透明）。读不懂的没有。
#[uniffi::export]
pub fn svg_mask(svg: String, size: u32) -> Option<Vec<u8>> {
    let tree = Tree::from_str(&svg, &Options::default()).ok()?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let mut map = Pixmap::new(size, size)?;
    let scale = size as f32 / width.max(height);
    let place = Transform::from_scale(scale, scale).post_translate(
        (size as f32 - width * scale) / 2.0,
        (size as f32 - height * scale) / 2.0,
    );
    resvg::render(&tree, place, &mut map.as_mut());
    Some(map.pixels().iter().map(|pixel| pixel.alpha()).collect())
}

/// SVG 图片：画成它自己写的大小的 `zoom` 倍，长的一边最多 `side` 个像素。读不懂的没有。
#[uniffi::export]
pub fn svg_image(svg: Vec<u8>, side: u32, zoom: f32) -> Option<Raster> {
    let tree = Tree::from_data(&svg, &Options::default()).ok()?;
    let size = tree.size();
    let scale = zoom.min(side as f32 / size.width().max(size.height()));
    let fit = |length: f32| ((length * scale).round() as u32).max(1);
    let mut map = Pixmap::new(fit(size.width()), fit(size.height()))?;
    resvg::render(
        &tree,
        Transform::from_scale(scale, scale),
        &mut map.as_mut(),
    );
    Some(Raster {
        width: map.width(),
        height: map.height(),
        pixels: map.take(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 图标只留透明度_不方的居中() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 12"><path fill="currentColor" d="M0 0h24v12H0z"/></svg>"##;
        let mask = svg_mask(svg.into(), 8).unwrap();
        assert_eq!(mask.len(), 64);
        let row = |at: usize| mask[at * 8 + 4];
        assert_eq!([row(0), row(3), row(4), row(7)], [0, 255, 255, 0]);
        assert_eq!(svg_mask("不是 SVG".into(), 8), None);
    }

    #[test]
    fn 图片照比例() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="#f00"/></svg>"##;
        let image = svg_image(svg.to_vec(), 100, 9.0).unwrap();
        assert_eq!((image.width, image.height), (100, 50));
        let small = svg_image(svg.to_vec(), 100, 3.0).unwrap();
        assert_eq!((small.width, small.height), (60, 30));
        assert_eq!(image.pixels[..4], [255, 0, 0, 255]);
    }
}
