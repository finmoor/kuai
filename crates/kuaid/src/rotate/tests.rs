use std::path::PathBuf;

use super::*;

/// JPEG：各段接上假的图像数据。
fn jpg(segments: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8];
    for (marker, body) in segments {
        out.extend([0xFF, *marker]);
        out.extend((body.len() as u16 + 2).to_be_bytes());
        out.extend(body);
    }
    out.extend(SCAN);
    out
}

/// 图像数据：里面有像标记的字节。
const SCAN: &[u8] = b"\xFF\xDA\0\x04\x01\x02data\xFF\0\xFF\xE1\0\x08Exif\0\0\xFF\xD9tail";

fn jfif() -> (u8, Vec<u8>) {
    (0xE0, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0".to_vec())
}

/// EXIF：各项是编号、类型、个数、值（4 字节），后面接一段别的数据。
fn exif(little: bool, entries: &[(u16, u16, u32, [u8; 4])], tail: &[u8]) -> (u8, Vec<u8>) {
    let short = |value: u16| {
        if little {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        }
    };
    let long = |value: u32| {
        if little {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        }
    };
    let mut out = EXIF.to_vec();
    out.extend(if little { b"II*\0" } else { b"MM\0*" });
    out.extend(long(8));
    out.extend(short(entries.len() as u16));
    for (tag, kind, count, value) in entries {
        out.extend(short(*tag));
        out.extend(short(*kind));
        out.extend(long(*count));
        out.extend(value);
    }
    out.extend(long(0));
    out.extend(tail);
    (0xE1, out)
}

/// 照看图程序的办法读方向：第一段 EXIF、第一张表。
fn orientation(bytes: &[u8]) -> Option<u16> {
    let at = bytes.windows(6).position(|part| part == EXIF)? + 6;
    let tiff = &bytes[at..];
    let little = tiff[0] == b'I';
    let number = |at: usize, len: usize| {
        let part = &tiff[at..at + len];
        let fold = |sum: usize, byte: &u8| sum << 8 | usize::from(*byte);
        match little {
            true => part.iter().rev().fold(0, fold),
            false => part.iter().fold(0, fold),
        }
    };
    let table = number(4, 4);
    let mut last = 0;
    let mut found = None;
    for index in 0..number(table, 2) {
        let at = table + 2 + index * 12;
        let tag = number(at, 2);
        assert!(tag > last, "各项没照编号排");
        last = tag;
        if tag == 0x112 {
            assert_eq!((number(at + 2, 2), number(at + 4, 4)), (3, 1));
            found = Some(number(at + 8, 2) as u16);
        }
    }
    found
}

#[test]
fn jpeg_只改方向_图像数据一个字节不动_转四次回到原样() {
    let xmp = |value: u8| {
        let mut body = XMP.to_vec();
        body.extend(format!(r#"<rdf tiff:Orientation="{value}" x="tiff:Orientation"/>"#).bytes());
        (0xE1, body)
    };
    for little in [true, false] {
        let six = if little { [6, 0, 0, 0] } else { [0, 6, 0, 0] };
        let origin = jpg(&[
            jfif(),
            exif(
                little,
                &[
                    (0x10F, 2, 4, *b"abc\0"),
                    (0x112, 3, 1, six),
                    (0x8769, 4, 1, [0; 4]),
                ],
                b"rest",
            ),
            xmp(6),
            (0xDB, vec![1; 64]),
        ]);
        let mut now = origin.clone();
        for want in [3, 8, 1, 6] {
            let next = jpeg(now.clone(), 1).unwrap();
            assert_eq!(orientation(&next), Some(want));
            assert_eq!(next.len(), origin.len());
            // 只有这两处不一样
            let changed = next.iter().zip(&now).filter(|(a, b)| a != b).count();
            assert_eq!(changed, 2);
            assert!(next.ends_with(SCAN));
            now = next;
        }
        assert_eq!(now, origin);
    }
    // 镜像过的
    let mirrored = jpg(&[exif(true, &[(0x112, 3, 1, [2, 0, 0, 0])], b"")]);
    let turns: Vec<_> = (1..=3)
        .map(|turns| orientation(&jpeg(mirrored.clone(), turns).unwrap()).unwrap())
        .collect();
    assert_eq!(turns, [7, 4, 5]);
    // 写坏的（0、9）当没转过
    let odd = jpg(&[exif(true, &[(0x112, 3, 1, [9, 0, 0, 0])], b"")]);
    assert_eq!(orientation(&jpeg(odd, 1).unwrap()), Some(6));
}

#[test]
fn jpeg_没写方向的补上_别的段原样留着() {
    // 没有 EXIF：放在 JFIF 后面
    for segments in [
        vec![],
        vec![jfif()],
        vec![jfif(), (0xE2, b"MPF\0MM".to_vec())],
    ] {
        let origin = jpg(&segments);
        let done = jpeg(origin.clone(), 3).unwrap();
        assert_eq!(orientation(&done), Some(8));
        let at = 2 + segments.first().map_or(0, |one| one.1.len() + 4);
        let added = done.len() - origin.len();
        assert_eq!(done[..at], origin[..at]);
        assert_eq!(done[at..at + 2], [0xFF, 0xE1]);
        assert_eq!(done[at + added..], origin[at..]);
        // 再转一次就地改，转回来是 1
        let back = jpeg(done.clone(), 1).unwrap();
        assert_eq!((orientation(&back), back.len()), (Some(1), done.len()));
    }
    // 有 EXIF、没写方向：别的项和它们指着的数据都在原来的位置
    for little in [true, false] {
        let entries = [(0x10F, 2, 4, *b"abc\0"), (0x8769, 4, 1, [0; 4])];
        let (_, old) = exif(little, &entries, b"pointed at");
        let done = jpeg(jpg(&[(0xE1, old.clone()), (0xDB, vec![1; 8])]), 1).unwrap();
        assert_eq!(orientation(&done), Some(6));
        let tiff = &done[12..];
        let old = &old[EXIF.len()..];
        assert_eq!((&tiff[..4], &tiff[8..old.len()]), (&old[..4], &old[8..]));
        assert!(done.ends_with(SCAN));
    }
}

#[test]
fn jpeg_坏的不改() {
    let good = jpg(&[jfif(), exif(true, &[(0x112, 3, 1, [1, 0, 0, 0])], b"")]);
    let end = good.len() - SCAN.len();
    // 图像数据还没开始就断了
    for len in 0..end + 1 {
        assert!(jpeg(good[..len].to_vec(), 1).is_err(), "{len}");
    }
    let wild = |tiff: &[u8]| jpg(&[(0xE1, [EXIF, tiff].concat())]);
    for tiff in [
        &b""[..],
        b"II*\0",
        b"XX*\0\x08\0\0\0\0\0\0\0\0\0",
        b"II*\0\xFF\xFF\xFF\xFF\0\0\0\0\0\0",
        b"II*\0\x08\0\0\0\xFF\xFF\0\0\0\0",
    ] {
        assert!(jpeg(wild(tiff), 1).is_err());
    }
    // 一段放不下了：说不支持，不丢里面的东西
    let full = jpg(&[exif(true, &[], &vec![0; 65_500])]);
    let err = jpeg(full, 1).unwrap_err();
    assert_eq!(ApiError::code_of(&err), Some(ErrorCode::Unsupported));
}

/// 一眼看得出转成什么样的点阵：一行一个串。
fn grid(rows: &[&str], bits: usize, align: usize) -> (Vec<u8>, usize, usize) {
    let (width, height) = (rows[0].len(), rows.len());
    let row = stride(width, bits, align).unwrap();
    let mut out = vec![0; row * height];
    for (y, text) in rows.iter().enumerate() {
        for (x, ch) in text.bytes().enumerate() {
            let value = ch - b'0';
            match bits {
                8.. => out[y * row + x * bits / 8..][..bits / 8].fill(value),
                _ => out[y * row + x * bits / 8] |= value << (8 - bits - x * bits % 8),
            }
        }
    }
    (out, width, height)
}

#[test]
fn 像素_各种位深都转得对() {
    let rows = ["0101100110", "1110000011", "0000000001"];
    let right = [
        "010", "011", "010", "001", "001", "000", "000", "001", "011", "110",
    ];
    let half = ["1000000000", "1100000111", "0110011010"];
    let left: Vec<String> = (right.iter().rev())
        .map(|row| row.chars().rev().collect())
        .collect();
    let left: Vec<&str> = left.iter().map(String::as_str).collect();
    for align in [1, 4] {
        for bits in [1, 2, 4, 8, 16, 24, 32, 48, 64] {
            let (pixels, width, height) = grid(&rows, bits, align);
            let bitmap = Bitmap {
                pixels: &pixels,
                width,
                height,
                bits,
                align,
            };
            for (turns, want) in [(1, &right[..]), (2, &half[..]), (3, &left[..])] {
                assert_eq!(
                    bitmap.turned(turns).unwrap(),
                    grid(want, bits, align).0,
                    "{bits} 位转 {turns} 次"
                );
            }
        }
    }
    // 数据不够、大得离谱的
    let bitmap = |width, height| Bitmap {
        pixels: &[0; 16],
        width,
        height,
        bits: 32,
        align: 4,
    };
    assert!(bitmap(3, 2).turned(1).is_err());
    assert!(bitmap(usize::MAX, 2).turned(1).is_err());
    assert!(bitmap(1 << 30, 1 << 30).turned(1).is_err());
}

/// 隔行存的 PNG，一个点一个字节；`more` 放在图像数据前面。
fn png_of(rows: &[&str], interlaced: bool, more: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    use std::io::Write as _;
    let (pixels, width, height) = grid(rows, 8, 1);
    let mut raw = Vec::new();
    let passes: &[(usize, usize, usize, usize)] = match interlaced {
        true => &[
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ],
        false => &[(0, 0, 1, 1)],
    };
    for (left, top, across, down) in passes.iter().copied().filter(|pass| pass.0 < width) {
        for y in (top..height).step_by(down) {
            raw.push(0);
            raw.extend((left..width).step_by(across).map(|x| pixels[y * width + x]));
        }
    }
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    zlib.write_all(&raw).unwrap();
    let mut out = PNG.to_vec();
    let size = [(width as u32).to_be_bytes(), (height as u32).to_be_bytes()].concat();
    put(
        &mut out,
        b"IHDR",
        &[&size[..], &[8, 0, 0, 0, u8::from(interlaced)]].concat(),
    );
    for (kind, body) in more {
        put(&mut out, kind, body);
    }
    put(&mut out, b"IDAT", &zlib.finish().unwrap());
    put(&mut out, b"tEXt", b"Author\0x");
    put(&mut out, b"IEND", b"");
    out
}

fn pixels_of(bytes: &[u8]) -> (png::OutputInfo, Vec<u8>) {
    let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    (info, pixels)
}

#[test]
fn png_转像素_颜色说明这些留着_转四次像素回到原样() {
    let rows = ["12345", "67890", "11223"];

    let size = [&3000u32.to_be_bytes()[..], &2000u32.to_be_bytes(), &[1]].concat();
    let more: [(&[u8; 4], &[u8]); 5] = [
        (b"iCCP", b"broken but kept"),
        (b"gAMA", &[0, 0, 0xB1, 0x8F]),
        (b"pHYs", &size),
        (b"iDOT", &[1; 28]),
        (b"teSt", b"safe"),
    ];
    for interlaced in [false, true] {
        let origin = png_of(&rows, interlaced, &more);
        let once = png(&origin, 1).unwrap();
        let (info, pixels) = pixels_of(&once);
        assert_eq!((info.width, info.height), (3, 5));
        assert_eq!(pixels, grid(&["161", "172", "283", "294", "305"], 8, 1).0);
        let names: Vec<String> = chunks(&once)
            .map(|(kind, _)| String::from_utf8_lossy(kind).into())
            .collect();
        assert_eq!(
            names,
            [
                "IHDR", "iCCP", "gAMA", "pHYs", "teSt", "IDAT", "tEXt", "IEND"
            ]
        );
        let body = |name: &[u8; 4]| {
            chunks(&once)
                .find(|(kind, _)| *kind == name)
                .unwrap()
                .1
                .to_vec()
        };
        assert_eq!(body(b"iCCP"), b"broken but kept");
        assert_eq!(
            body(b"pHYs"),
            [&2000u32.to_be_bytes()[..], &3000u32.to_be_bytes(), &[1]].concat()
        );

        let mut now = origin.clone();
        for _ in 0..4 {
            now = png(&now, 1).unwrap();
        }
        assert_eq!(pixels_of(&now).1, pixels_of(&origin).1);
        assert_eq!(pixels_of(&png(&origin, 2).unwrap()).1, {
            let mut turned = grid(&rows, 8, 1).0;
            turned.reverse();
            turned
        });
        assert_eq!(
            png(&png(&origin, 1).unwrap(), 3).unwrap(),
            png(&png(&origin, 2).unwrap(), 2).unwrap()
        );
    }
}

#[test]
fn png_各种颜色_透明都不丢() {
    use png::{BitDepth as D, ColorType as C};
    for (color, depth) in [
        (C::Grayscale, D::One),
        (C::Grayscale, D::Sixteen),
        (C::GrayscaleAlpha, D::Eight),
        (C::Indexed, D::Two),
        (C::Indexed, D::Eight),
        (C::Rgb, D::Eight),
        (C::Rgba, D::Eight),
        (C::Rgba, D::Sixteen),
    ] {
        let row = stride(7, color.samples() * depth as usize, 1).unwrap();
        // 一行末尾没用到的几位是 0
        let spare = row * 8 - 7 * color.samples() * depth as usize;
        let mut pixels: Vec<u8> = (0..row * 5).map(|at| (at * 37 + 11) as u8).collect();
        for y in 0..5 {
            pixels[y * row + row - 1] &= 0xFFu8 << spare;
        }
        let mut origin = Vec::new();
        let mut encoder = png::Encoder::new(&mut origin, 7, 5);
        encoder.set_color(color);
        encoder.set_depth(depth);
        if color == C::Indexed {
            encoder.set_palette(
                (0..=255)
                    .flat_map(|at| [at, 1, 2])
                    .take(3 << depth as usize)
                    .collect::<Vec<u8>>(),
            );
            encoder.set_trns(vec![0, 128]);
        }
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();

        let once = png(&origin, 1).unwrap();
        let info = pixels_of(&once).0;
        assert_eq!(
            (info.width, info.height, info.color_type, info.bit_depth),
            (5, 7, color, depth)
        );
        for name in [b"PLTE", b"tRNS"] {
            let find = |bytes| {
                chunks(bytes)
                    .find(|(kind, _)| *kind == name)
                    .map(|(_, body)| body.to_vec())
            };
            assert_eq!(find(&once), find(&origin));
        }
        let back = png(&once, 3).unwrap();
        assert_eq!(pixels_of(&back).1, pixels, "{color:?} {depth:?}");
    }
}

#[test]
fn png_坏的_截断的_解开太大的报错() {
    let good = png_of(&["12345", "67890"], false, &[]);
    let data = good.windows(4).position(|part| part == b"IDAT").unwrap();
    for len in 8..data + 10 {
        assert!(png(&good[..len], 1).is_err(), "{len}");
    }
    let mut wrong = good.clone();
    wrong[data + 6] ^= 0xFF;
    assert!(png(&wrong, 1).is_err());
    // 写着很大、数据很少
    let mut huge = good.clone();
    huge[16..24].copy_from_slice(&[0, 1, 0, 0, 0, 1, 0, 0]);
    let mut fixed = PNG.to_vec();
    for (kind, body) in chunks(&huge) {
        put(&mut fixed, kind, body);
    }
    let err = png(&fixed, 1).unwrap_err();
    assert_eq!(
        ApiError::code_of(&err),
        Some(ErrorCode::Unsupported),
        "{err:#}"
    );
}

/// BMP：`header` 是头多长，`tail` 接在像素后面。`rows` 从下往上，照存着的先后。
fn bmp_of(rows: &[&str], bits: usize, header: usize, down: bool, tail: &[u8]) -> Vec<u8> {
    let (pixels, width, height) = grid(rows, bits, 4);
    let start = 14 + header + if bits <= 8 { 4 << bits } else { 0 };
    let mut out = vec![0; start];
    out[..2].copy_from_slice(b"BM");
    let mut set = |at: usize, value: u32| out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    set(2, (start + pixels.len() + tail.len()) as u32);
    set(10, start as u32);
    set(14, header as u32);
    if header == 12 {
        set(18, (width | height << 16) as u32);
        set(22, (1 | bits << 16) as u32);
    } else {
        set(18, width as u32);
        set(
            22,
            if down {
                (height as i32).wrapping_neg() as u32
            } else {
                height as u32
            },
        );
        set(26, (1 | bits << 16) as u32);
        set(34, pixels.len() as u32);
        set(38, 3000);
        set(42, 2000);
    }
    if header >= 124 {
        set(126, (start - 14 + pixels.len()) as u32);
    }
    out.extend(pixels);
    out.extend(tail);
    out
}

#[test]
fn bmp_连同文件头一起转_转四次一个字节不差() {
    // 看着是 12 / 34 / 56，从下往上存
    let (up, down) = (["56", "34", "12"], ["12", "34", "56"]);
    // 转完看着是 531 / 642
    let (up_once, down_once) = (["642", "531"], ["531", "642"]);
    for bits in [4, 8, 24, 32] {
        for header in [12, 40, 124] {
            for top in [false, true].into_iter().filter(|top| header != 12 || !top) {
                let (before, after) = if top {
                    (&down[..], &down_once[..])
                } else {
                    (&up[..], &up_once[..])
                };
                let origin = bmp_of(before, bits, header, top, b"profile");
                let once = bmp(&origin, 1).unwrap();
                let mut want = bmp_of(after, bits, header, top, b"profile");
                if header != 12 {
                    want[38..46].rotate_left(4);
                }
                assert_eq!(once, want, "{bits} 位、头 {header}、从上往下 {top}");
                let mut now = once;
                for _ in 0..3 {
                    now = bmp(&now, 1).unwrap();
                }
                assert_eq!(now, origin);
                assert_eq!(bmp(&bmp(&origin, 2).unwrap(), 2).unwrap(), origin);
            }
        }
    }
}

#[test]
fn bmp_坏的_截断的报错() {
    let good = bmp_of(&["12", "34"], 24, 40, false, b"");
    for len in 0..good.len() {
        assert!(bmp(&good[..len], 1).is_err(), "{len}");
    }
    for (at, value) in [
        (18, 0u32),
        (18, u32::MAX),
        (22, 0),
        (22, i32::MIN as u32),
        (10, 0),
        (10, u32::MAX),
        (14, 7),
        (28, 5),
        (30, 3),
    ] {
        let mut wrong = good.clone();
        wrong[at..at + 4].copy_from_slice(&value.to_le_bytes());
        assert!(bmp(&wrong, 1).is_err(), "{at} {value}");
    }
}

// ---------- 存回文件 ----------

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("kuai-rotate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn put(&self, name: &str, bytes: &[u8]) -> FsRotate {
        std::fs::write(self.0.join(name), bytes).unwrap();
        self.ask(name, 1)
    }

    fn ask(&self, name: &str, turns: u8) -> FsRotate {
        let repo = self.0.to_string_lossy().into_owned();
        FsRotate {
            expect: files::stat(&repo, name).unwrap().into(),
            path: name.to_string(),
            repo,
            turns,
            confine: false,
        }
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = (std::fs::read_dir(&self.0).unwrap().flatten())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn 存回文件_看过以后被改了的不存() {
    let dir = Dir::new("save");
    let origin = jpg(&[exif(true, &[(0x112, 3, 1, [1, 0, 0, 0])], b"")]);
    let mut ask = dir.put("a.jpg", &origin);
    for want in [6, 3, 8, 1] {
        let done = rotate(&ask).unwrap();
        assert!(!done.conflict);
        assert_eq!(
            orientation(&std::fs::read(dir.0.join("a.jpg")).unwrap()),
            Some(want)
        );
        // 接着转：用上一次回的
        ask.expect = done.stat.into();
    }
    assert_eq!(std::fs::read(dir.0.join("a.jpg")).unwrap(), origin);

    // 别人改了、删了：不动
    let other = jpg(&[jfif()]);
    dir.put("a.jpg", &other);
    let done = rotate(&ask).unwrap();
    assert!(done.conflict && done.stat.size == other.len() as u64);
    assert_eq!(std::fs::read(dir.0.join("a.jpg")).unwrap(), other);
    std::fs::remove_file(dir.0.join("a.jpg")).unwrap();
    let done = rotate(&ask).unwrap();
    assert!(done.conflict && !done.stat.exists);
    assert!(dir.names().is_empty());
}

#[test]
fn 存不回的说明原因_文件不动_不留临时文件() {
    let _lang = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
    let dir = Dir::new("refuse");
    for (name, bytes, want) in [
        ("a.gif", &b"GIF89a......"[..], "GIF 图片不支持旋转后保存"),
        ("a.svg", b"<svg/>", "SVG 图片不支持旋转后保存"),
        ("a.txt", b"hello", "此文件不支持旋转后保存"),
        ("empty.png", b"", "此文件不支持旋转后保存"),
    ] {
        let err = rotate(&dir.put(name, bytes)).unwrap_err();
        assert_eq!(
            (ApiError::code_of(&err), err.to_string().as_str()),
            (Some(ErrorCode::Unsupported), want)
        );
        assert_eq!(std::fs::read(dir.0.join(name)).unwrap(), bytes);
    }
    let err = rotate(&dir.put("bad.png", &PNG[..8])).unwrap_err();
    assert_eq!(err.to_string(), "图片数据无效");
    let mut ask = dir.put("b.jpg", &jpg(&[]));
    for turns in [0, 4] {
        ask.turns = turns;
        assert_eq!(
            ApiError::code_of(&rotate(&ask).unwrap_err()),
            Some(ErrorCode::BadRequest)
        );
    }
    // 太大的不读进来
    let huge = std::fs::File::create(dir.0.join("huge.png")).unwrap();
    huge.set_len(FILE_MAX + 1).unwrap();
    drop(huge);
    let err = rotate(&dir.ask("huge.png", 1)).unwrap_err();
    assert_eq!(err.to_string(), "图片过大");
    std::fs::create_dir(dir.0.join("dir.png")).unwrap();
    assert!(rotate(&dir.ask("dir.png", 1)).is_err());
    assert_eq!(
        dir.names(),
        [
            "a.gif",
            "a.svg",
            "a.txt",
            "b.jpg",
            "bad.png",
            "dir.png",
            "empty.png",
            "huge.png"
        ]
    );
}

#[test]
fn 只认仓库里的() {
    let dir = Dir::new("confine");
    let mut ask = dir.put("a.jpg", &jpg(&[]));
    ask.confine = true;
    assert!(!rotate(&ask).unwrap().conflict);
    std::fs::create_dir(dir.0.join("repo")).unwrap();
    ask.repo = dir.0.join("repo").to_string_lossy().into_owned();
    ask.path = "../a.jpg".into();
    assert!(rotate(&ask).is_err());
}

/// 权限、软链接、只读的和 `fs.write` 一样：都走它。
#[cfg(unix)]
#[test]
fn 权限不变_软链接还是软链接() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = Dir::new("mode");
    dir.put("a.jpg", &jpg(&[]));
    let full = dir.0.join("a.jpg");
    std::fs::set_permissions(&full, std::fs::Permissions::from_mode(0o640)).unwrap();
    std::os::unix::fs::symlink("a.jpg", dir.0.join("link.jpg")).unwrap();
    assert!(!rotate(&dir.ask("link.jpg", 1)).unwrap().conflict);
    assert!(
        std::fs::symlink_metadata(dir.0.join("link.jpg"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(
        std::fs::metadata(&full).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert_eq!(orientation(&std::fs::read(&full).unwrap()), Some(6));
}
