//! 照开头几个字节认出 PNG、JPEG、WebP 和它们的宽高，不解码。

/// 一张图是什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
}

const PNG: &str = "image/png";
const JPEG: &str = "image/jpeg";
const WEBP: &str = "image/webp";

/// 照扩展名该是哪一种；别的种类是 None。
pub fn mime_of(name: &str) -> Option<&'static str> {
    let (stem, extension) = name.rsplit_once('.')?;
    match extension.to_ascii_lowercase().as_str() {
        _ if stem.is_empty() => None,
        "png" => Some(PNG),
        "jpg" | "jpeg" => Some(JPEG),
        "webp" => Some(WEBP),
        _ => None,
    }
}

/// 认不出、宽高是 0、内容不全的是 None。
pub fn look(bytes: &[u8]) -> Option<Seen> {
    let (mime, (width, height)) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        (PNG, png(bytes)?)
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        (JPEG, jpeg(bytes)?)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12)? == b"WEBP" {
        (WEBP, webp(bytes)?)
    } else {
        return None;
    };
    (width > 0 && height > 0).then_some(Seen {
        mime,
        width,
        height,
    })
}

fn at<const N: usize>(bytes: &[u8], from: usize) -> Option<[u8; N]> {
    bytes.get(from..from.checked_add(N)?)?.try_into().ok()
}

fn png(bytes: &[u8]) -> Option<(u32, u32)> {
    (at(bytes, 12)? == *b"IHDR").then_some(())?;
    Some((
        u32::from_be_bytes(at(bytes, 16)?),
        u32::from_be_bytes(at(bytes, 20)?),
    ))
}

/// 宽高在头一个 SOF 段里。
fn jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut from = 2;
    loop {
        let [lead, marker] = at(bytes, from)?;
        if lead != 0xff {
            return None;
        }
        match marker {
            // 段之间可以垫几个 0xff
            0xff => {
                from += 1;
                continue;
            }
            // 后面没有长度的
            0x01 | 0xd0..=0xd8 => {
                from += 2;
                continue;
            }
            // 到像素了、到头了
            0xd9 | 0xda => return None,
            // SOF0～SOF15，去掉 DHT、JPG、DAC
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                let height = u16::from_be_bytes(at(bytes, from + 5)?);
                let width = u16::from_be_bytes(at(bytes, from + 7)?);
                return Some((width.into(), height.into()));
            }
            _ => from += 2 + usize::from(u16::from_be_bytes(at(bytes, from + 2)?)),
        }
    }
}

fn webp(bytes: &[u8]) -> Option<(u32, u32)> {
    let three = |from: usize| {
        let [a, b, c] = at(bytes, from)?;
        Some(u32::from_le_bytes([a, b, c, 0]) + 1)
    };
    match &at::<4>(bytes, 12)? {
        b"VP8X" => Some((three(24)?, three(27)?)),
        b"VP8L" => {
            (*bytes.get(20)? == 0x2f).then_some(())?;
            let bits = u32::from_le_bytes(at(bytes, 21)?);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8 " => {
            (at(bytes, 23)? == [0x9d, 0x01, 0x2a]).then_some(())?;
            let side = |from| Some(u32::from(u16::from_le_bytes(at(bytes, from)?) & 0x3fff));
            Some((side(26)?, side(28)?))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        out.extend(width.to_be_bytes());
        out.extend(height.to_be_bytes());
        out
    }

    fn webp_of(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [b"RIFF\0\0\0\0WEBP", &kind[..], b"\0\0\0\0", body].concat()
    }

    #[test]
    fn 三种图的宽高() {
        let seen = |bytes: &[u8]| look(bytes).map(|one| (one.mime, one.width, one.height));
        assert_eq!(seen(&png_of(1280, 800)), Some((PNG, 1280, 800)));
        let jpeg = [
            &[0xff, 0xd8][..],
            &[0xff, 0xe0, 0, 4, 1, 2],
            // DHT 不是 SOF；段之间垫了 0xff
            &[0xff, 0xc4, 0, 3, 9],
            &[0xff, 0xff, 0xc2, 0, 11, 8, 3, 32, 5, 0],
        ]
        .concat();
        assert_eq!(seen(&jpeg), Some((JPEG, 1280, 800)));
        // VP8X：宽高各减一，三个字节
        let extended = [0x10, 0, 0, 0, 0xff, 4, 0, 0x1f, 3, 0];
        assert_eq!(seen(&webp_of(b"VP8X", &extended)), Some((WEBP, 1280, 800)));
        let bits: u32 = (1280 - 1) | ((800 - 1) << 14);
        let lossless = [&[0x2f][..], &bits.to_le_bytes()].concat();
        assert_eq!(seen(&webp_of(b"VP8L", &lossless)), Some((WEBP, 1280, 800)));
        let lossy = [0, 0, 0, 0x9d, 0x01, 0x2a, 0, 5, 0x20, 3];
        assert_eq!(seen(&webp_of(b"VP8 ", &lossy)), Some((WEBP, 1280, 800)));
    }

    #[test]
    fn 不认得的_不全的_宽高是零的没有() {
        let whole = png_of(4, 4);
        for bytes in [
            &b"<svg/>"[..],
            b"GIF89a\x01\0\x01\0",
            b"",
            &whole[..20],
            &png_of(0, 4),
            &[0xff, 0xd8, 0xff],
            // 一直没有 SOF
            &[0xff, 0xd8, 0xff, 0xda, 0, 2],
            // 长度写的 0：不能原地打转
            &[0xff, 0xd8, 0xff, 0xe0, 0, 0],
            b"RIFF\0\0\0\0WEBPVP8Z",
            b"RIFF",
        ] {
            assert_eq!(look(bytes), None, "{bytes:?}");
        }
    }

    #[test]
    fn 照扩展名() {
        assert_eq!(mime_of("a.PNG"), Some(PNG));
        assert_eq!(mime_of("a.en.jpeg"), Some(JPEG));
        assert_eq!(mime_of("a.webp"), Some(WEBP));
        for name in ["a.svg", "a.gif", "png", ".png", "a."] {
            assert_eq!(mime_of(name), None, "{name}");
        }
    }
}
