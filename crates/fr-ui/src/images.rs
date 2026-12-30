//! 要画出来的图（[`KeptImage`]），和认图片的格式：先看类型（`image/png`），认不出再看开头几个字节。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::{
    App, Global, Image, ImageFormat, ImageSource, ImgResourceLoader, RenderImage, Resource, Window,
};

/// 都放下以后过这么久才去掉：这一帧可能还画着；切走又切回来、重新读了一遍的接着用，不用再解
pub const LINGER: Duration = Duration::from_secs(10);

/// 要画出来的一张图。拿着它，解开的图就留着；同一张图（内容一样）拿着的都放下了，过 [`LINGER`] 去掉。
///
/// GPUI 把解开的图和显存里的贴图按内容一直记着，没人看了也不去掉，看过的越多占得越多：一张 2560×1504 的
/// 在内存、显存里各占 14.7 MB。所以要画的图都先交给它，别把 `Arc<Image>`、路径直接给 `img()`。
#[derive(Clone)]
pub struct KeptImage(Arc<Held>);

struct Held {
    what: What,
    dropped: UnboundedSender<What>,
}

#[derive(Clone)]
enum What {
    Data(Arc<Image>),
    /// 这台电脑上的文件
    File(Arc<Path>),
}

#[derive(PartialEq, Eq, Hash)]
enum Key {
    Data(u64),
    File(Arc<Path>),
}

/// 有人拿着的。
struct Kept {
    held: HashMap<Key, Weak<Held>>,
    dropped: UnboundedSender<What>,
}

impl Global for Kept {}

impl KeptImage {
    pub fn new(image: impl Into<Arc<Image>>, cx: &mut App) -> KeptImage {
        KeptImage::keep(What::Data(image.into()), cx)
    }

    pub fn file(path: &Path, cx: &mut App) -> KeptImage {
        KeptImage::keep(What::File(path.into()), cx)
    }

    fn keep(what: What, cx: &mut App) -> KeptImage {
        if !cx.has_global::<Kept>() {
            let dropped = watch(cx);
            cx.set_global(Kept {
                held: HashMap::new(),
                dropped,
            });
        }
        let kept = cx.global_mut::<Kept>();
        let key = what.key();
        if let Some(held) = kept.held.get(&key).and_then(Weak::upgrade) {
            return KeptImage(held);
        }
        let dropped = kept.dropped.clone();
        let held = Arc::new(Held { what, dropped });
        kept.held.insert(key, Arc::downgrade(&held));
        KeptImage(held)
    }
}

/// 是同一张（内容一样）。
impl PartialEq for KeptImage {
    fn eq(&self, other: &KeptImage) -> bool {
        self.0.what.key() == other.0.what.key()
    }
}

impl From<&KeptImage> for ImageSource {
    fn from(image: &KeptImage) -> ImageSource {
        image.0.what.source()
    }
}

impl From<KeptImage> for ImageSource {
    fn from(image: KeptImage) -> ImageSource {
        ImageSource::from(&image)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // 可能在别的线程里、程序正在退出（没人收了）
        let _ = self.dropped.unbounded_send(self.what.clone());
    }
}

impl What {
    fn key(&self) -> Key {
        match self {
            What::Data(image) => Key::Data(image.id()),
            What::File(path) => Key::File(path.clone()),
        }
    }

    fn source(&self) -> ImageSource {
        match self {
            What::Data(image) => ImageSource::Image(image.clone()),
            What::File(path) => ImageSource::Resource(Resource::Path(path.clone())),
        }
    }

    /// 解开了的图；还在解、解不开的没有。
    fn decoded(&self, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
        match self {
            What::Data(image) => image.clone().get_render_image(window, cx),
            What::File(path) => {
                let resource = Resource::Path(path.clone());
                window.get_asset::<ImgResourceLoader>(&resource, cx)?.ok()
            }
        }
    }
}

/// 放下了的从返回的这一头送来，过 [`LINGER`] 去掉。
fn watch(cx: &mut App) -> UnboundedSender<What> {
    let (dropped, mut drops) = unbounded::<What>();
    cx.spawn(async move |cx| {
        while let Some(what) = drops.next().await {
            let wait = cx.background_executor().timer(LINGER);
            cx.spawn(async move |cx| {
                wait.await;
                cx.update(|cx| forget(&what, cx));
            })
            .detach();
        }
    })
    .detach();
    dropped
}

/// 没人拿着 `what` 了：解开的图、贴图都去掉，还在解的不解了。
fn forget(what: &What, cx: &mut App) {
    let (key, held) = (what.key(), &mut cx.global_mut::<Kept>().held);
    // 又有人拿着了；拿起来又放下过的，前一次已经去掉了
    if (held.get(&key)).is_none_or(|one| one.strong_count() > 0) {
        return;
    }
    held.remove(&key);
    // 解开的图只有经窗口才拿得到；一个窗口都没有的，贴图也就没有
    let decoded = cx.windows().into_iter().find_map(|window| {
        let decoded = window.update(cx, |_, window, cx| what.decoded(window, cx));
        decoded.ok().flatten()
    });
    if let Some(image) = decoded {
        cx.drop_image(image, None);
    }
    what.source().remove_asset(cx);
}

/// 图片的格式：先看给的类型（`image/png`），认不出再看开头几个字节。对话视图（`chat/`）的图也用它。
pub fn image_format(mime: &str, bytes: &[u8]) -> Option<ImageFormat> {
    let mime = mime.split(';').next().unwrap_or_default().trim();
    let by_type = match mime.to_ascii_lowercase().as_str() {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" | "image/jpg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::Webp),
        "image/svg+xml" => Some(ImageFormat::Svg),
        "image/bmp" => Some(ImageFormat::Bmp),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some(ImageFormat::Ico),
        _ => None,
    };
    by_type.or_else(|| sniff_image(bytes))
}

/// 看开头几个字节认图片格式。
pub fn sniff_image(bytes: &[u8]) -> Option<ImageFormat> {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    Some(match bytes {
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [0xFF, 0xD8, 0xFF, ..] => ImageFormat::Jpeg,
        [b'G', b'I', b'F', b'8', ..] => ImageFormat::Gif,
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => ImageFormat::Webp,
        [b'B', b'M', ..] => ImageFormat::Bmp,
        [0, 0, 1, 0, ..] => ImageFormat::Ico,
        _ if text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg")) => {
            ImageFormat::Svg
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::prelude::*;
    use gpui_kit::{
        Context, Image, ImageFormat, ImageSource, RenderImage, TestAppContext, Window,
        WindowHandle, div, img, px,
    };

    use super::{KeptImage, LINGER};

    /// 画着这几张图的窗口。
    struct Wall(Vec<KeptImage>);

    impl Render for Wall {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .children(self.0.iter().map(|one| img(one).size(px(20.))))
        }
    }

    /// 一张纯色的 PNG。
    fn png(shade: u8) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(8, 8, image::Rgba([shade, 0, 0, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    fn picture(shade: u8) -> Arc<Image> {
        Arc::new(Image::from_bytes(ImageFormat::Png, png(shade)))
    }

    /// 解开的图还留着没有、贴图还在不在。
    fn left(
        image: &ImageSource,
        drawn: &RenderImage,
        window: &WindowHandle<Wall>,
        cx: &mut TestAppContext,
    ) -> (bool, bool) {
        let seen = |_: &mut Wall, window: &mut Window, cx: &mut Context<Wall>| {
            (
                image.is_asset_cached(cx),
                window.has_image_atlas_entry(drawn),
            )
        };
        window.update(cx, seen).unwrap()
    }

    /// 换成画着 `images`，画完。
    fn hang(window: &WindowHandle<Wall>, images: Vec<KeptImage>, cx: &mut TestAppContext) {
        let change = |wall: &mut Wall, _: &mut Window, cx: &mut Context<Wall>| {
            wall.0 = images;
            cx.notify();
        };
        window.update(cx, change).unwrap();
        cx.run_until_parked();
    }

    fn wait(cx: &mut TestAppContext) {
        cx.executor().advance_clock(LINGER);
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn 都放下以后_解开的图和贴图一起去掉(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| Wall(Vec::new()));
        let data = picture(1);
        let source = ImageSource::Image(data.clone());
        let kept = cx.update(|cx| KeptImage::new(data.clone(), cx));
        // 内容一样的是同一张：两处各拿一份
        let again = cx.update(|cx| KeptImage::new(picture(1), cx));
        assert!(kept == again && kept != cx.update(|cx| KeptImage::new(picture(2), cx)));
        hang(&window, vec![kept], cx);
        // 解好了再画一遍
        cx.run_until_parked();
        let decoded = |_: &mut Wall, window: &mut Window, cx: &mut Context<Wall>| {
            data.clone().get_render_image(window, cx)
        };
        let drawn = window.update(cx, decoded).unwrap().expect("解开了");
        hang(&window, vec![again.clone()], cx);
        assert_eq!(left(&source, &drawn, &window, cx), (true, true));

        // 还有一处拿着
        hang(&window, Vec::new(), cx);
        wait(cx);
        assert_eq!(left(&source, &drawn, &window, cx), (true, true));

        // 都放下了，马上又拿起来：接着用
        drop(again);
        cx.run_until_parked();
        let back = cx.update(|cx| KeptImage::new(picture(1), cx));
        wait(cx);
        assert_eq!(left(&source, &drawn, &window, cx), (true, true));

        drop(back);
        cx.run_until_parked();
        assert_eq!(
            left(&source, &drawn, &window, cx),
            (true, true),
            "先留一会儿"
        );
        wait(cx);
        assert_eq!(left(&source, &drawn, &window, cx), (false, false));
    }

    #[gpui_kit::test]
    fn 这台电脑上的文件_放下以后也去掉(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("kuai-kept-image-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.png");
        std::fs::write(&file, png(3)).unwrap();
        cx.executor().allow_parking();
        let kept = cx.update(|cx| KeptImage::file(&file, cx));
        let source = ImageSource::from(&kept);
        let window = cx.add_window(|_, _| Wall(vec![kept]));
        cx.run_until_parked();
        assert!(cx.update(|cx| source.is_asset_cached(cx)));
        hang(&window, Vec::new(), cx);
        wait(cx);
        assert!(!cx.update(|cx| source.is_asset_cached(cx)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
