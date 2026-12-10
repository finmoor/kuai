//! 认图片的格式：先看类型（`image/png`），认不出再看开头几个字节。Markdown 预览、对话里的图都用。

use gpui_kit::ImageFormat;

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
