//! SVG 画成点阵：插件的图标当遮罩上色，插件内容里的 SVG 图片。安卓自己只认 VectorDrawable。

use std::path::Path;
use std::sync::{Arc, OnceLock};

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::fontdb::Database;
use resvg::usvg::{Options, Tree};

/// 画好的一张图：一个像素四个字节（RGBA，颜色已乘过透明度）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// 手机系统的字体；没写字体的、写的手机上没有的用这一种
const FONTS: &str = "/system/fonts";
const FONT: &str = "Roboto";

/// 画图里的字用的字体，只读一次。
fn fonts() -> Arc<Database> {
    static READ: OnceLock<Arc<Database>> = OnceLock::new();
    READ.get_or_init(|| Arc::new(read_fonts(Path::new(FONTS))))
        .clone()
}

fn read_fonts(dir: &Path) -> Database {
    let mut names: Vec<String> = (std::fs::read_dir(dir).into_iter().flatten().flatten())
        .filter_map(|file| file.file_name().into_string().ok())
        .collect();
    names.sort_by_cached_key(|name| rank(name));
    let mut fonts = Database::new();
    for name in names {
        // 不是字体的读不成，略过
        let _ = fonts.load_font_file(dir.join(name));
    }
    // 一份中日韩字体里各地的写法都有：留简体的
    let others: Vec<_> = (fonts.faces())
        .filter(|face| (face.families.iter()).all(|(name, _)| other_han(name)))
        .map(|face| face.id)
        .collect();
    for id in others {
        fonts.remove_face(id);
    }
    fonts.set_sans_serif_family(FONT);
    // 认不出的字体（Arial、Helvetica 这些）都落到 serif 上
    fonts.set_serif_family(FONT);
    fonts.set_monospace_family("Droid Sans Mono");
    fonts
}

/// 一个字在选中的字体里没有时按读进来的先后找：汉字的在前，黑体在宋体前。
fn rank(file: &str) -> (bool, bool, String) {
    (file.contains("Serif"), !file.contains("CJK"), file.into())
}

/// 中日韩字体里不是简体的那几份（「Noto Sans CJK JP」）。
fn other_han(family: &str) -> bool {
    family.contains(" CJK ") && !family.ends_with(" SC")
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
    let mut options = Options::default();
    // 压过的（svgz）看不出有没有字，照有的算
    if svg.starts_with(&[0x1f, 0x8b]) || svg.windows(5).any(|part| part == b"<text") {
        options.fontdb = fonts();
        options.font_family = FONT.into();
    }
    let tree = Tree::from_data(&svg, &options).ok()?;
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
    fn 汉字先找黑体的简体() {
        let mut files = [
            "Roboto-Regular.ttf",
            "NotoSerifCJK-Regular.ttc",
            "NotoSansCJK-Regular.ttc",
            "NotoSerif-Regular.ttf",
        ];
        files.sort_by_cached_key(|name| rank(name));
        assert_eq!(files[0], "NotoSansCJK-Regular.ttc");
        assert_eq!(files[2], "NotoSerifCJK-Regular.ttc");
        assert!(other_han("Noto Sans CJK JP"));
        assert!(!other_han("Noto Sans CJK SC"));
        assert!(!other_han("Roboto"));
    }

    #[test]
    fn 没有字体也照样画别的() {
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'><rect width='4' height='4' fill='#f00'/><text y='4'>字</text></svg>";
        let image = svg_image(svg.into(), 100, 1.0).unwrap();
        assert_eq!(image.pixels[..4], [255, 0, 0, 255]);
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
