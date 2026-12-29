//! 图片转方向存回文件（`fs.rotate`，[`FsRotate`](crate::protocol::FsRotate)）：哪些存得回。各端照它决定按钮，
//! kuaid 存之前照它再认一遍；转的活在 kuaid 的 `rotate.rs`。
//!
//! 只看内容，不看扩展名：`.jpg` 里可能是 PNG。JPEG 只改方向的标记，PNG、BMP 转像素，都不损失画质。动图、
//! WebP、SVG 这些存不回。

use crate::i18n::tr;
use crate::tf;

/// 比这大的不转
pub const FILE_MAX: u64 = 64 << 20;

/// 存得回的几种。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Png,
    Bmp,
}

/// 转了能不能存回；不能的是给人看的原因。`bytes` 是文件的内容，只有开头一段也行（PNG 要到图像数据为止，
/// 不够长的当成不是动图）。
pub fn savable(bytes: &[u8]) -> Result<Kind, String> {
    let still = |format: &str| Err(tf!("{format} 图片不支持旋转后保存", format));
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Ok(Kind::Jpeg)
    } else if bytes.starts_with(PNG) {
        match animated(bytes) {
            true => Err(tr("动图不支持旋转后保存").to_string()),
            false => Ok(Kind::Png),
        }
    } else if bytes.starts_with(b"BM") && bytes.len() >= 34 {
        // 压缩过的（RLE、里面是 JPEG 或 PNG）不转
        let plain = bytes[14..18] == [12, 0, 0, 0] || matches!(bytes[30..34], [0 | 3 | 6, 0, 0, 0]);
        match plain {
            true => Ok(Kind::Bmp),
            false => still("BMP"),
        }
    } else if bytes.starts_with(b"GIF8") {
        still("GIF")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        still("WebP")
    } else if bytes.starts_with(&[0, 0, 1, 0]) {
        still("ICO")
    } else if crate::textfile::looks_svg(bytes) {
        still("SVG")
    } else {
        Err(tr("此文件不支持旋转后保存").to_string())
    }
}

/// PNG 开头的八个字节。
pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// PNG 是动图：图像数据前面有一段 `acTL`。
fn animated(bytes: &[u8]) -> bool {
    let mut at = PNG.len();
    while let Some(head) = bytes.get(at..at + 8) {
        match &head[4..] {
            b"acTL" => return true,
            b"IDAT" => return false,
            _ => {}
        }
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        at = at.saturating_add(len).saturating_add(12);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 哪些存得回_照内容认() {
        let _lang = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
        let png =
            |chunk: &[u8]| [PNG, &[0, 0, 0, 1], b"gAMA", &[0; 5], &[0, 0, 0, 0], chunk].concat();
        assert_eq!(savable(&[0xFF, 0xD8, 0xFF, 0xE0]), Ok(Kind::Jpeg));
        assert_eq!(savable(&png(b"IDAT")), Ok(Kind::Png));
        assert_eq!(savable(PNG), Ok(Kind::Png));
        assert!(savable(&png(b"acTL")).unwrap_err().contains("动图"));
        // 长度写成最大的不出错
        let wild = [PNG, &[0xFF; 4], b"gAMA"].concat();
        assert_eq!(savable(&wild), Ok(Kind::Png));

        let bmp = |header: u8, packed: u8| {
            let mut bytes = vec![0u8; 54];
            bytes[..2].copy_from_slice(b"BM");
            (bytes[14], bytes[30]) = (header, packed);
            bytes
        };
        assert_eq!(savable(&bmp(40, 0)), Ok(Kind::Bmp));
        assert_eq!(savable(&bmp(12, 9)), Ok(Kind::Bmp));
        assert!(savable(&bmp(40, 1)).is_err());

        for (bytes, format) in [
            (&b"GIF89a"[..], "GIF"),
            (b"RIFF\0\0\0\0WEBPVP8 ", "WebP"),
            (&[0, 0, 1, 0, 1, 0], "ICO"),
            (b"\n<?xml version=\"1.0\"?><svg/>", "SVG"),
        ] {
            assert!(savable(bytes).unwrap_err().contains(format), "{format}");
        }
        for bytes in [&b""[..], b"BM", b"hello", b"%PDF-1.7"] {
            assert_eq!(savable(bytes), Err("此文件不支持旋转后保存".to_string()));
        }
    }
}
