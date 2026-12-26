//! 读 zip：照末尾的目录认里面有什么（带 zip64），解「不压缩」「deflate」两种。

use std::fs::File;
use std::io::{BufReader, Read, Seek as _, SeekFrom};
use std::path::Path;

use flate2::read::DeflateDecoder;
use fr_core::files::local_to_epoch;
use fr_core::schedule::Wall;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Reply, cancelled};

use super::tree::{Kind, Tree, text};
use super::{Body, fill, le, said};

/// 链接指向哪写在内容里，比这长的不是链接。
const LINK_MAX: u64 = 4096;
/// 目录里的一项、内容前面的头，固定的那一段有多长。
const ENTRY: usize = 46;
const LOCAL: usize = 30;
/// 放不下、写在 zip64 里的。
const WIDE: u64 = 0xffff_ffff;

/// 一个文件的内容在哪。
#[derive(Clone, Copy)]
pub struct Packed {
    method: u16,
    locked: bool,
    /// 解开以后的校验
    pub crc: u32,
    /// 压着的有多长
    size: u64,
    /// 从第几个字节起，头也算
    offset: u64,
}

fn broken() -> RpcError {
    RpcError::new(RpcError::BROKEN, "不是 zip 或文件不全").en("Not a zip file, or incomplete")
}

/// 开头是不是 zip：有文件的，或空的。
pub fn is(head: &[u8]) -> bool {
    let marks = [b"PK\x03\x04", b"PK\x05\x06", b"PK\x07\x08"];
    marks.iter().any(|mark| head.starts_with(*mark))
}

/// 从 `at` 起的 `N` 个字节。
fn bytes<const N: usize>(file: &mut File, at: u64) -> Reply<[u8; N]> {
    let mut buffer = [0; N];
    file.seek(SeekFrom::Start(at)).map_err(|_| broken())?;
    match fill(file, &mut buffer).map_err(said)? {
        read if read == N => Ok(buffer),
        _ => Err(broken()),
    }
}

/// 末尾的那张目录。
struct Directory {
    at: u64,
    size: u64,
    /// zip 前面多出来的字节（自解压的程序）
    shift: u64,
}

fn directory(file: &mut File) -> Reply<Directory> {
    /// 目录后面的那一段，不算末尾的注释（最长 65535 字节）
    const END: usize = 22;
    let whole = file.metadata().map_err(said)?.len();
    let from = whole.saturating_sub(65535 + END as u64);
    file.seek(SeekFrom::Start(from)).map_err(said)?;
    let mut tail = Vec::new();
    file.take(65535 + END as u64)
        .read_to_end(&mut tail)
        .map_err(said)?;
    let end = (tail.windows(END)).rposition(|one| one.starts_with(b"PK\x05\x06"));
    let end = end.ok_or_else(broken)?;
    let record = &tail[end..];
    let count = le(&record[10..12]);
    let (size, at) = (le(&record[12..16]), le(&record[16..20]));
    let end = from + end as u64;
    if size == WIDE || at == WIDE || count == 0xffff {
        match wide(file, end)? {
            Some(found) => return Ok(found),
            // 正好 65535 个文件的不用 zip64
            None if size != WIDE && at != WIDE => {}
            None => return Err(broken()),
        }
    }
    let shift = end.checked_sub(size + at).ok_or_else(broken)?;
    Ok(Directory {
        at: at + shift,
        size,
        shift,
    })
}

/// zip64 的那一份，写在普通的（从 `end` 起）前面。没有是 None。
fn wide(file: &mut File, end: u64) -> Reply<Option<Directory>> {
    let Some(at) = end.checked_sub(20) else {
        return Ok(None);
    };
    let locator: [u8; 20] = bytes(file, at)?;
    if !locator.starts_with(b"PK\x06\x07") {
        return Ok(None);
    }
    let stated = le(&locator[8..16]);
    // 前面多出来一段的不在写着的位置，在这一块的紧前面
    for at in [Some(stated), end.checked_sub(76)].into_iter().flatten() {
        let record: [u8; 56] = match bytes(file, at) {
            Ok(record) if record.starts_with(b"PK\x06\x06") => record,
            _ => continue,
        };
        let shift = at.checked_sub(stated).ok_or_else(broken)?;
        return Ok(Some(Directory {
            at: (le(&record[48..56]).checked_add(shift)).ok_or_else(broken)?,
            size: le(&record[40..48]),
            shift,
        }));
    }
    Err(broken())
}

/// 末尾有没有那张目录：前面多出来一段的（自解压、`#!` 开头的）只看开头认不出。
pub fn ends(file: &mut File) -> Reply<bool> {
    match directory(file) {
        Ok(_) => Ok(true),
        Err(err) if err.is(RpcError::BROKEN) => Ok(false),
        Err(err) => Err(err),
    }
}

/// 附加的一段段里编号是 `id` 的。
fn extra(mut bytes: &[u8], id: u64) -> Option<&[u8]> {
    let mut found = None;
    while let Some((head, rest)) = bytes.split_at_checked(4) {
        let (body, rest) = rest.split_at((le(&head[2..4]) as usize).min(rest.len()));
        if le(&head[..2]) == id {
            found = Some(body);
        }
        bytes = rest;
    }
    found
}

/// DOS 的日期、时间，不带时区，照本机的算。毫秒。
fn dos(date: u64, time: u64) -> u64 {
    // 没写的是 0，月份、日子是从 1 起的：往前退
    let month = ((date >> 5) & 15) as i32 - 1;
    let year = 1980 + (date >> 9) as i32 + month.div_euclid(12);
    let first = Wall::new(year, month.rem_euclid(12) as u32 + 1, 1, 0, 0);
    let days = (date & 31) as i64 - 1;
    let minutes = first.minutes() + days * 1440 + ((time >> 11) * 60 + ((time >> 5) & 63)) as i64;
    millis(local_to_epoch(minutes * 60 + (time & 31) as i64 * 2))
}

/// 秒 → 毫秒；1970 年以前的当不知道。
fn millis(seconds: i64) -> u64 {
    u64::try_from(seconds).unwrap_or(0) * 1000
}

pub fn index(source: &Path) -> Reply<Tree> {
    let mut file = File::open(source).map_err(said)?;
    let Directory { at, size, shift } = directory(&mut file)?;
    let whole = file.metadata().map_err(said)?.len();
    if at.checked_add(size).is_none_or(|end| end > whole) {
        return Err(broken());
    }
    file.seek(SeekFrom::Start(at)).map_err(said)?;
    let mut input = BufReader::new(file).take(size);
    let mut part = |length: u64| {
        let mut bytes = Vec::new();
        let read = (&mut input).take(length).read_to_end(&mut bytes);
        read.map(|_| bytes).map_err(said)
    };
    let mut tree = Tree::new();
    loop {
        if cancelled() {
            return Err(RpcError::cancelled());
        }
        let head = part(ENTRY as u64)?;
        if head.len() < ENTRY {
            return Ok(tree);
        }
        if !head.starts_with(b"PK\x01\x02") {
            return Err(broken());
        }
        let name = part(le(&head[28..30]))?;
        let more = part(le(&head[30..32]))?;
        part(le(&head[32..34]))?;

        // zip64：放不下的几样照先后写在这里
        let mut wide = extra(&more, 1).unwrap_or_default();
        let mut number = |at: usize| -> Reply<u64> {
            match le(&head[at..at + 4]) {
                WIDE => {
                    let (number, rest) = wide.split_at_checked(8).ok_or_else(broken)?;
                    wide = rest;
                    Ok(le(number))
                }
                number => Ok(number),
            }
        };
        let (size, packed, offset) = (number(24)?, number(20)?, number(42)?);
        let body = Packed {
            method: le(&head[10..12]) as u16,
            locked: head[8] & 1 != 0,
            crc: le(&head[16..20]) as u32,
            size: packed,
            offset: offset.checked_add(shift).ok_or_else(broken)?,
        };
        let mtime = match extra(&more, 0x5455) {
            Some([flags, a, b, c, d, ..]) if flags & 1 != 0 => {
                millis(i64::from(i32::from_le_bytes([*a, *b, *c, *d])))
            }
            _ => dos(le(&head[14..16]), le(&head[12..14])),
        };
        // 有的单独带着 UTF-8 的名字
        let named = extra(&more, 0x7075).filter(|named| named.len() > 5);
        let mut name = text(named.map_or(&name[..], |named| &named[5..]));
        // Windows 上有的程序拿 \ 当分隔
        if !name.contains('/') {
            name = name.replace('\\', "/");
        }
        // 高 16 位是权限和哪一种，Unix 上压的才有
        let unix = le(&head[40..42]) as u32;
        let link = (unix >> 12 == 0o12 && size <= LINK_MAX)
            .then(|| link(source, &body))
            .transpose()?
            .flatten();
        let kind = match link {
            Some(to) => Kind::Link { to, hard: false },
            None if name.ends_with('/') => Kind::Dir(Default::default()),
            None => Kind::File {
                size,
                body: Body::Zip(body),
            },
        };
        tree.put(&name, mtime, unix & 0o7777, kind)?;
    }
}

/// 链接指向哪；取不出来的（加了密、不认的压缩方法）、太长的当普通文件，是 None。
fn link(source: &Path, body: &Packed) -> Reply<Option<String>> {
    if body.locked || !matches!(body.method, 0 | 8) {
        return Ok(None);
    }
    let mut content = Vec::new();
    let mut input = read(source, body)?.take(LINK_MAX + 1);
    input.read_to_end(&mut content).map_err(said)?;
    Ok((content.len() as u64 <= LINK_MAX).then(|| text(&content)))
}

pub fn read(source: &Path, body: &Packed) -> Reply<Box<dyn Read>> {
    if body.locked {
        return Err(RpcError::new(RpcError::LOCKED, "加了密").en("Encrypted"));
    }
    let method = body.method;
    if !matches!(method, 0 | 8) {
        let message = format!("不支持这种压缩方法（{method}）");
        let english = format!("Unsupported compression method ({method})");
        return Err(RpcError::new(RpcError::UNSUPPORTED, message).en(english));
    }
    if body.size == 0 {
        return Ok(Box::new(std::io::empty()));
    }
    let mut file = File::open(source).map_err(said)?;
    let head: [u8; LOCAL] = bytes(&mut file, body.offset)?;
    if !head.starts_with(b"PK\x03\x04") {
        return Err(broken());
    }
    let skip = le(&head[26..28]) + le(&head[28..30]);
    file.seek(SeekFrom::Current(skip as i64)).map_err(said)?;
    let raw = file.take(body.size);
    Ok(match method {
        0 => Box::new(raw),
        _ => Box::new(DeflateDecoder::new(raw)),
    })
}
