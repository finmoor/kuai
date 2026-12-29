//! `fs.rotate`：图片顺时针转几个 90° 存回原处，不损失画质。哪些存得回见 [`fr_core::rotate`]。
//!
//! - JPEG 不解开：只改 EXIF 里的方向（没有的补一段），图像数据一个字节不动。XMP 里另写了一份的一起改。
//! - PNG 解开、转像素、再压，位深、颜色类型不变，颜色配置、文字说明这些段原样留着。
//! - BMP 直接挪像素，连同文件头里的宽高。
//!
//! 写回走 [`files::write`]：看过以后被别人改了就不写，先写旁边的临时文件再替换，权限、软链接都和它一样。

use std::io::Cursor;
use std::sync::Mutex;

use anyhow::{Context as _, Result, bail};
use fr_core::files;
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode, FsRotate, FsStat, FsWrite, FsWritten};
use fr_core::rotate::{FILE_MAX, Kind, PNG, savable};
use fr_core::tf;

use crate::sync::LockExt as _;

/// 解开的像素最多这么多字节（转的时候是两份）
const PIXELS_MAX: usize = 256 << 20;

/// 一次只转一张：每张都可能占几百 MB
static ONE: Mutex<()> = Mutex::new(());

pub fn rotate(params: &FsRotate) -> Result<FsWritten> {
    if !(1..=3).contains(&params.turns) {
        bail!(ApiError::new(
            ErrorCode::BadRequest,
            "turns must be 1, 2 or 3"
        ));
    }
    let _one = ONE.locked();
    let (stat, bytes) = match read(params)? {
        Read::Same(stat, bytes) => (stat, bytes),
        Read::Changed(stat) => {
            return Ok(FsWritten {
                conflict: true,
                stat,
            });
        }
    };
    let kind = savable(&bytes).map_err(|why| ApiError::new(ErrorCode::Unsupported, why))?;
    let turned = match kind {
        Kind::Jpeg => jpeg(bytes, params.turns)?,
        Kind::Png => png(&bytes, params.turns)?,
        Kind::Bmp => bmp(&bytes, params.turns)?,
    };
    let write = FsWrite {
        repo: params.repo.clone(),
        path: params.path.clone(),
        create: false,
        expect: Some(stat.into()),
    };
    files::write(&write, &turned)
}

enum Read {
    Same(FsStat, Vec<u8>),
    Changed(FsStat),
}

/// 整个读进来；和看的时候不一样的不读。
fn read(params: &FsRotate) -> Result<Read> {
    let (repo, path) = (params.repo.as_str(), params.path.as_str());
    let stat = match params.confine {
        true => files::stat_confined(repo, path)?,
        false => files::stat(repo, path)?,
    };
    if stat.dir {
        bail!("{}", tf!("{path} 是目录", path));
    }
    if !stat.exists || (stat.mtime, stat.size) != (params.expect.mtime, params.expect.size) {
        return Ok(Read::Changed(stat));
    }
    if stat.size > FILE_MAX {
        bail!(ApiError::new(ErrorCode::Unsupported, tr("图片过大")));
    }
    let mut bytes = Vec::with_capacity(stat.size as usize);
    while (bytes.len() as u64) < stat.size {
        let at = bytes.len() as u64;
        let (now, part) = match params.confine {
            true => files::read_confined(repo, path, at, files::READ_MAX, None)?,
            false => files::read(repo, path, at, files::READ_MAX, None)?,
        };
        // 读到一半变了
        if (now.mtime, now.size) != (stat.mtime, stat.size) || part.is_empty() {
            return Ok(Read::Changed(now));
        }
        bytes.extend_from_slice(&part);
    }
    Ok(Read::Same(stat, bytes))
}

fn bad() -> anyhow::Error {
    anyhow::anyhow!(tr("图片数据无效"))
}

fn too_big() -> anyhow::Error {
    ApiError::new(ErrorCode::Unsupported, tr("图片过大")).into()
}

// ---------- JPEG ----------

const EXIF: &[u8] = b"Exif\0\0";
const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
/// EXIF 里「方向」的编号
const ORIENTATION: u16 = 0x0112;

/// 方向 `from`（1～8）再顺时针转 `turns` 次是几。
fn turned(from: u16, turns: u8) -> u16 {
    // 没翻过的一圈，镜像过的一圈
    let rings = [[1, 6, 3, 8], [2, 7, 4, 5]];
    for ring in rings {
        if let Some(at) = ring.iter().position(|one| *one == from) {
            return ring[(at + usize::from(turns)) % 4];
        }
    }
    // 写坏的当没写
    turned(1, turns)
}

fn jpeg(mut bytes: Vec<u8>, turns: u8) -> Result<Vec<u8>> {
    // 图像数据前面的各段：标记、长度（连自己两个字节）、内容
    let (mut at, mut exif, mut xmp, mut insert) = (2, None, None, 2);
    loop {
        let head = bytes.get(at..at + 4).ok_or_else(bad)?;
        if head[0] != 0xFF {
            return Err(bad());
        }
        let marker = head[1];
        match marker {
            // 前面垫的
            0xFF => {
                at += 1;
                continue;
            }
            0xDA => break,
            // 没有长度的几种不该出现在这里
            0x00 | 0x01 | 0xD0..=0xD9 => return Err(bad()),
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes([head[2], head[3]]));
        let body = (at + 4, at + 2 + len);
        let content = bytes.get(body.0..body.1).ok_or_else(bad)?;
        match marker {
            // JFIF 照规矩是第一段，补的放在它后面
            0xE0 if at == 2 => insert = body.1,
            0xE1 if exif.is_none() && content.starts_with(EXIF) => exif = Some((at, body)),
            0xE1 if xmp.is_none() && content.starts_with(XMP) => xmp = Some(body),
            _ => {}
        }
        at = body.1;
    }
    if let Some((from, to)) = xmp {
        xmp_turned(&mut bytes[from..to], turns);
    }
    match exif {
        Some((start, (from, to))) => {
            let tiff = tiff_turned(&bytes[from + EXIF.len()..to], turns)?;
            bytes.splice(start..to, segment(&tiff)?);
        }
        None => {
            // 小端，一张只有「方向」的表
            let mut tiff = b"II*\0\x08\0\0\0\x01\0".to_vec();
            tiff.extend(entry(true, turned(1, turns)));
            tiff.extend([0; 4]);
            bytes.splice(insert..insert, segment(&tiff)?);
        }
    }
    Ok(bytes)
}

/// 一段 EXIF。
fn segment(tiff: &[u8]) -> Result<Vec<u8>> {
    let len = u16::try_from(2 + EXIF.len() + tiff.len()).ok();
    // 一段只放得下 64 KB
    let len =
        len.ok_or_else(|| ApiError::new(ErrorCode::Unsupported, tr("此文件不支持旋转后保存")))?;
    let mut out = vec![0xFF, 0xE1];
    out.extend(len.to_be_bytes());
    out.extend(EXIF);
    out.extend(tiff);
    Ok(out)
}

/// 「方向」那一项：编号、类型（SHORT）、一个、值。
fn entry(little: bool, value: u16) -> [u8; 12] {
    let mut out = [0; 12];
    let fields = [(0, ORIENTATION), (2, 3), (8, value)];
    for (at, field) in fields {
        out[at..at + 2].copy_from_slice(&if little {
            field.to_le_bytes()
        } else {
            field.to_be_bytes()
        });
    }
    out[4..8].copy_from_slice(&if little {
        1u32.to_le_bytes()
    } else {
        1u32.to_be_bytes()
    });
    out
}

/// EXIF 里改好方向的一份。别的项里写着各自的位置，都不挪：原来没有「方向」的，整张表抄到末尾、加上它。
fn tiff_turned(tiff: &[u8], turns: u8) -> Result<Vec<u8>> {
    let little = match tiff.get(..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        _ => return Err(bad()),
    };
    let short = |at: usize| {
        let bytes = tiff.get(at..at + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let long = |at: usize| {
        let bytes = tiff.get(at..at + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    let table = long(4).ok_or_else(bad)? as usize;
    let count = short(table).ok_or_else(bad)?;
    let entries = table + 2..table + 2 + usize::from(count) * 12;
    let next = tiff.get(entries.end..entries.end + 4).ok_or_else(bad)?;
    let mut out = tiff.to_vec();
    // 排在哪一项前面：各项照编号从小到大
    let mut place = entries.end;
    for at in entries.clone().step_by(12) {
        let tag = short(at).ok_or_else(bad)?;
        if tag == ORIENTATION {
            // 类型写成别的也认，改成该有的
            let now = match short(at + 2) {
                Some(4) => long(at + 8).ok_or_else(bad)? as u16,
                _ => short(at + 8).ok_or_else(bad)?,
            };
            out[at..at + 12].copy_from_slice(&entry(little, turned(now, turns)));
            return Ok(out);
        }
        if tag > ORIENTATION {
            place = place.min(at);
        }
    }
    // 位置要是双数
    if out.len() % 2 == 1 {
        out.push(0);
    }
    let start = out.len() as u32;
    let count = count.checked_add(1).ok_or_else(bad)?;
    out.extend(if little {
        count.to_le_bytes()
    } else {
        count.to_be_bytes()
    });
    out.extend(&tiff[entries.start..place]);
    out.extend(entry(little, turned(1, turns)));
    out.extend(&tiff[place..entries.end]);
    out.extend(next);
    out[4..8].copy_from_slice(&if little {
        start.to_le_bytes()
    } else {
        start.to_be_bytes()
    });
    Ok(out)
}

/// XMP 里的方向（`tiff:Orientation="6"`，或者写成一个标签）改成一样的；长短不变。
fn xmp_turned(bytes: &mut [u8], turns: u8) {
    const NAME: &[u8] = b"tiff:Orientation";
    let mut at = 0;
    while let Some(found) = bytes[at..]
        .windows(NAME.len())
        .position(|part| part == NAME)
    {
        at += found + NAME.len();
        // `="6"`、`='6'`、`>6<`
        let value = match bytes.get(at..at + 4) {
            Some([b'=', b'"' | b'\'', value, b'"' | b'\'']) => Some((at + 2, *value)),
            Some([b'>', value, b'<', _]) => Some((at + 1, *value)),
            _ => None,
        };
        if let Some((place, value @ b'1'..=b'8')) = value {
            bytes[place] = b'0' + turned(u16::from(value - b'0'), turns) as u8;
        }
    }
}

// ---------- 像素 ----------

/// 一幅点阵：各行接着放，一行补齐到 `align` 字节。
struct Bitmap<'a> {
    pixels: &'a [u8],
    width: usize,
    height: usize,
    /// 一个点几位
    bits: usize,
    align: usize,
}

/// 一行几个字节。
fn stride(width: usize, bits: usize, align: usize) -> Option<usize> {
    let bytes = width.checked_mul(bits)?.div_ceil(8);
    bytes.checked_next_multiple_of(align)
}

impl Bitmap<'_> {
    /// 顺时针转 `turns` 次；补齐的位、字节都是 0。
    fn turned(&self, turns: u8) -> Result<Vec<u8>> {
        let (width, height) = (self.width, self.height);
        let (wide, high) = if turns == 2 {
            (width, height)
        } else {
            (height, width)
        };
        let from = stride(width, self.bits, self.align).ok_or_else(too_big)?;
        let to = stride(wide, self.bits, self.align).ok_or_else(too_big)?;
        let size = to
            .checked_mul(high)
            .filter(|size| *size <= PIXELS_MAX)
            .ok_or_else(too_big)?;
        if from
            .checked_mul(height)
            .is_none_or(|size| self.pixels.len() < size)
        {
            return Err(bad());
        }
        let mut out = vec![0; size];
        // 一小块一小块地转：一整行地读、一整列地写，大图每个点都落在缓存外面
        const BLOCK: usize = 64;
        for top in (0..high).step_by(BLOCK) {
            for left in (0..wide).step_by(BLOCK) {
                for y in top..(top + BLOCK).min(high) {
                    for x in left..(left + BLOCK).min(wide) {
                        let (col, row) = match turns {
                            1 => (y, height - 1 - x),
                            2 => (width - 1 - x, height - 1 - y),
                            _ => (width - 1 - y, x),
                        };
                        let (source, target) = (&self.pixels[row * from..], &mut out[y * to..]);
                        if self.bits >= 8 {
                            let size = self.bits / 8;
                            target[x * size..][..size]
                                .copy_from_slice(&source[col * size..][..size]);
                        } else {
                            // 一个字节里先放高位
                            let mask = (1u8 << self.bits) - 1;
                            let shift = |at: usize| 8 - self.bits - at * self.bits % 8;
                            let value = source[col * self.bits / 8] >> shift(col) & mask;
                            target[x * self.bits / 8] |= value << shift(x);
                        }
                    }
                }
            }
        }
        Ok(out)
    }
}

// ---------- PNG ----------

fn png(bytes: &[u8], turns: u8) -> Result<Vec<u8>> {
    let mut decoder =
        png::Decoder::new_with_limits(Cursor::new(bytes), png::Limits { bytes: PIXELS_MAX });
    decoder.set_transformations(png::Transformations::IDENTITY);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info().map_err(unpack)?;
    let size = reader
        .output_buffer_size()
        .filter(|size| *size <= PIXELS_MAX);
    let size = size.ok_or_else(too_big)?;
    let mut pixels = vec![0; size];
    let info = reader.next_frame(&mut pixels).map_err(unpack)?;
    drop(reader);
    let (width, height) = (info.width, info.height);
    let bits = info.color_type.samples() * info.bit_depth as usize;
    let bitmap = Bitmap {
        pixels: &pixels,
        width: width as usize,
        height: height as usize,
        bits,
        align: 1,
    };
    let out = bitmap.turned(turns)?;
    drop(pixels);
    let (wide, high) = if turns == 2 {
        (width, height)
    } else {
        (height, width)
    };

    // 只借它压图像数据，别的段照抄原来的
    let mut packed = Vec::new();
    let mut encoder = png::Encoder::new(&mut packed, wide, high);
    encoder.set_color(info.color_type);
    encoder.set_depth(info.bit_depth);
    if info.color_type == png::ColorType::Indexed {
        encoder.set_palette(vec![0; 3 << info.bit_depth as usize]);
    }
    let mut writer = encoder.write_header().context(tr("图片数据无效"))?;
    writer.write_image_data(&out).context(tr("图片数据无效"))?;
    writer.finish().context(tr("图片数据无效"))?;
    drop(out);

    let mut done = PNG.to_vec();
    let mut data = false;
    for (kind, body) in chunks(bytes) {
        match kind {
            b"IHDR" if body.len() == 13 => {
                let mut header = body.to_vec();
                header[..4].copy_from_slice(&wide.to_be_bytes());
                header[4..8].copy_from_slice(&high.to_be_bytes());
                // 压出来的不是隔行的
                header[12] = 0;
                put(&mut done, kind, &header);
            }
            b"IDAT" => {
                if !std::mem::replace(&mut data, true) {
                    for (kind, body) in chunks(&packed).filter(|(kind, _)| *kind == b"IDAT") {
                        put(&mut done, kind, body);
                    }
                }
            }
            // 横竖两个方向的分辨率
            b"pHYs" if body.len() == 9 && turns != 2 => {
                let swapped = [&body[4..8], &body[..4], &body[8..]].concat();
                put(&mut done, kind, &swapped);
            }
            _ if keeps(kind) => put(&mut done, kind, body),
            _ => {}
        }
        if kind == b"IEND" {
            break;
        }
    }
    Ok(done)
}

/// 解不开的：太大和坏了分开说。
fn unpack(err: png::DecodingError) -> anyhow::Error {
    match err {
        png::DecodingError::LimitsExceeded => too_big(),
        _ => bad(),
    }
}

/// 图像数据换了还留着的段：认得的、写明和图像数据无关的（第四个字母小写）。别的不留，比如苹果的 `iDOT`，
/// 里面记着旧的图像数据分成哪几截。
fn keeps(kind: &[u8; 4]) -> bool {
    const KNOWN: [&[u8; 4]; 16] = [
        b"PLTE", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"cICP", b"mDCV", b"cLLI", b"sBIT",
        b"bKGD", b"hIST", b"tIME", b"IEND", b"sPLT", b"eXIf",
    ];
    KNOWN.contains(&kind) || kind[3].is_ascii_lowercase()
}

/// PNG 里的各段：名字、内容。写坏的到那里为止。
fn chunks(bytes: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
    let mut rest = bytes.get(PNG.len()..).unwrap_or_default();
    std::iter::from_fn(move || {
        let (len, after) = rest.split_first_chunk::<4>()?;
        let (kind, after) = after.split_first_chunk::<4>()?;
        let len = u32::from_be_bytes(*len) as usize;
        let body = after.get(..len)?;
        rest = after.get(len.checked_add(4)?..).unwrap_or_default();
        Some((kind, body))
    })
}

fn put(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend((body.len() as u32).to_be_bytes());
    let from = out.len();
    out.extend(kind);
    out.extend(body);
    let crc = crc(&out[from..]);
    out.extend(crc.to_be_bytes());
}

/// PNG 每段末尾的校验（CRC-32）。
fn crc(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

// ---------- BMP ----------

fn bmp(bytes: &[u8], turns: u8) -> Result<Vec<u8>> {
    let short = |at: usize| -> Option<u16> {
        Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
    };
    let long = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let start = long(10).ok_or_else(bad)? as usize;
    let header = long(14).ok_or_else(bad)? as usize;
    // 最老的一种宽、高各占两个字节
    let old = header == 12;
    let (width, height, bits) = match old {
        true => (
            short(18).map(i32::from),
            short(20).map(i32::from),
            short(24),
        ),
        false => (
            long(18).map(|value| value as i32),
            long(22).map(|value| value as i32),
            short(28),
        ),
    };
    let (Some(width), Some(height), Some(bits)) = (width, height, bits) else {
        return Err(bad());
    };
    let fine = matches!(bits, 1 | 2 | 4 | 8 | 16 | 24 | 32)
        && (old || header >= 40)
        && width > 0
        && height != 0
        // 写着各颜色占哪几位的只有这两种
        && (old || long(30) == Some(0) || matches!(bits, 16 | 32))
        && start >= 14 + header.min(bytes.len());
    if !fine {
        return Err(bad());
    }
    // 高是负的：从上往下放。平常的从下往上放，看着顺时针转，存着的是逆时针转
    let down = height < 0;
    let (wide, high) = (width as usize, height.unsigned_abs() as usize);
    let bits = usize::from(bits);
    let size = (stride(wide, bits, 4).and_then(|row| row.checked_mul(high))).ok_or_else(bad)?;
    let end = start
        .checked_add(size)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(bad)?;
    let bitmap = Bitmap {
        pixels: &bytes[start..end],
        width: wide,
        height: high,
        bits,
        align: 4,
    };
    let pixels = bitmap.turned(if down { turns } else { 4 - turns })?;

    let mut out = Vec::with_capacity(bytes.len() + pixels.len() - size);
    out.extend(&bytes[..start]);
    out.extend(&pixels);
    out.extend(&bytes[end..]);
    // 每行补齐的不一样，大小会变：写着大小、后面那一段在哪的跟着变
    let grown = |value: u32| (i64::from(value) + pixels.len() as i64 - size as i64) as u32;
    let mut set = |at: usize, value: &[u8]| out[at..at + value.len()].copy_from_slice(value);
    set(2, &grown(long(2).unwrap_or(0)).to_le_bytes());
    if turns != 2 {
        match old {
            true => {
                set(18, &(high as u16).to_le_bytes());
                set(20, &(wide as u16).to_le_bytes());
            }
            false => {
                let sign = if down { -1 } else { 1 };
                let high = i32::try_from(high).map_err(|_| bad())?;
                set(18, &high.to_le_bytes());
                set(22, &(width * sign).to_le_bytes());
                // 横竖两个方向的分辨率
                set(38, &bytes[42..46]);
                set(42, &bytes[38..42]);
            }
        }
    }
    if !old {
        if let Some(value) = long(34).filter(|value| *value != 0) {
            set(34, &grown(value).to_le_bytes());
        }
        // 第五版的颜色配置，位置从头部开始算
        if header >= 124
            && let Some(value) = long(126).filter(|value| *value as usize + 14 >= end)
        {
            set(126, &grown(value).to_le_bytes());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
