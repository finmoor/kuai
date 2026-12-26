//! 读 tar：从头走一遍，记下每个文件从第几个字节起。压过的（gzip）从头解到那里再读。

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead as _, BufReader, Read};
use std::path::Path;

use flate2::bufread::GzDecoder;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Reply, cancelled};

use super::tree::{Kind, Tree, text};
use super::{Body, Passed, fill, said};

const BLOCK: usize = 512;
/// 长名字、附加的几样存在单独的一项里，比这大的不是正常的。
const NOTE_MAX: u64 = 1 << 20;
/// 稀疏文件最多这么多段。
const SPANS_MAX: usize = 1 << 20;
/// 附加的几样里用得上的。
const NOTED: [&str; 9] = [
    "path",
    "linkpath",
    "size",
    "mtime",
    "GNU.sparse.map",
    "GNU.sparse.name",
    "GNU.sparse.size",
    "GNU.sparse.realsize",
    "GNU.sparse.major",
];
/// 跳过去时每解这么多字节说一声。
const STEP: u64 = 32 << 20;

/// 一个文件的内容在哪。
pub struct Place {
    /// 从第几个字节起（压过的照解开以后算）
    offset: u64,
    sparse: Option<Sparse>,
}

/// 稀疏文件：只存着有内容的几段。
struct Sparse {
    /// 各段从哪起、多长；读不出来的数是 [`u64::MAX`]，取的时候报坏了
    spans: Vec<(u64, u64)>,
    /// 存着的一共多长
    kept: u64,
    /// 有哪几段写在内容开头，取的时候再读
    inside: bool,
}

impl Place {
    /// 另占多少内存：一行里能写出很多段。
    pub fn heavy(&self) -> usize {
        (self.sparse.as_ref()).map_or(0, |sparse| size_of_val(&sparse.spans[..]))
    }
}

fn broken() -> RpcError {
    RpcError::new(RpcError::BROKEN, "不是 tar 或文件不全").en("Not a tar file, or incomplete")
}

/// 从头往后读的 tar。
enum Input {
    /// 没压过的：跳过去就是挪位置
    Plain(BufReader<File>),
    Packed(Box<Gunzip>),
}

impl Input {
    fn open(source: &Path) -> Reply<Input> {
        let mut file = BufReader::new(File::open(source).map_err(said)?);
        Ok(match gzipped(file.fill_buf().map_err(said)?) {
            true => Input::Packed(Box::new(Gunzip(Some(GzDecoder::new(file))))),
            false => Input::Plain(file),
        })
    }

    /// 一块；到头了是 None，只剩半块的是坏了。
    fn block(&mut self) -> Reply<Option<[u8; BLOCK]>> {
        let mut block = [0; BLOCK];
        match fill(self, &mut block).map_err(said)? {
            0 => Ok(None),
            BLOCK => Ok(Some(block)),
            _ => Err(broken()),
        }
    }

    /// 往后跳。`passed`：解过去多少字节了、一共要跳多少。
    fn skip(&mut self, length: u64, passed: Passed) -> Reply<()> {
        let packed = match self {
            Input::Plain(file) => {
                let length = i64::try_from(length).map_err(|_| broken())?;
                return file.seek_relative(length).map_err(|_| broken());
            }
            Input::Packed(packed) => packed,
        };
        let mut buffer = vec![0; 64 << 10];
        let (mut done, mut told) = (0, 0);
        while done < length {
            if cancelled() {
                return Err(RpcError::cancelled());
            }
            let most = (length - done).min(buffer.len() as u64) as usize;
            match packed.read(&mut buffer[..most]).map_err(said)? {
                0 => break,
                read => done += read as u64,
            }
            if done - told >= STEP {
                told = done;
                passed(done, length);
            }
        }
        Ok(())
    }
}

impl Read for Input {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Input::Plain(file) => file.read(buffer),
            Input::Packed(packed) => packed.read(buffer),
        }
    }
}

/// 解 gzip：接着写了几份的都解，后面补的 0 不管。解完是 None。
struct Gunzip(Option<GzDecoder<BufReader<File>>>);

impl Read for Gunzip {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while let Some(member) = &mut self.0 {
            let read = member.read(buffer)?;
            if read > 0 || buffer.is_empty() {
                return Ok(read);
            }
            let Some(mut rest) = self.0.take().map(GzDecoder::into_inner) else {
                break;
            };
            if rest.fill_buf()?.first().is_some_and(|byte| *byte != 0) {
                self.0 = Some(GzDecoder::new(rest));
            }
        }
        Ok(0)
    }
}

fn gzipped(head: &[u8]) -> bool {
    head.starts_with(&[0x1f, 0x8b])
}

/// 开头的 512 个字节像不像 tar：压过的，或第一块的校验和对得上。
pub fn is(head: &[u8; BLOCK]) -> bool {
    gzipped(head) || (*head != [0; BLOCK] && sound(head))
}

/// 到第一个 0 为止。
fn field(bytes: &[u8]) -> &[u8] {
    let end = bytes.iter().position(|byte| *byte == 0);
    &bytes[..end.unwrap_or(bytes.len())]
}

/// 开头写着的数，后面跟着别的不管；一位也没有的是 None。
fn leading(text: &[u8], radix: u32) -> Option<i64> {
    let text = text.trim_ascii_start();
    let sign = usize::from(matches!(text.first(), Some(b'-' | b'+')));
    let digits = text[sign..].iter();
    let count = digits.take_while(|byte| (**byte as char).is_digit(radix));
    let end = sign + count.count();
    i64::from_str_radix(std::str::from_utf8(&text[..end]).ok()?, radix).ok()
}

/// 整个是一个数；空的是 0。
fn whole(text: &[u8]) -> Option<u64> {
    match text.trim_ascii() {
        [] => Some(0),
        text => std::str::from_utf8(text).ok()?.parse().ok(),
    }
}

/// 头里的数：八进制的；最高位是 1 的是二进制（放不下时 GNU tar 这样写），补码。
fn number(bytes: &[u8]) -> Option<i64> {
    if bytes[0] & 0x80 == 0 {
        return match field(bytes).trim_ascii() {
            [] => Some(0),
            text => leading(text, 8),
        };
    }
    let first = i128::from(bytes[0] & 0x7f);
    let first = if first & 0x40 == 0 {
        first
    } else {
        first - 0x80
    };
    let all = (bytes[1..].iter()).fold(first, |all, byte| (all << 8) | i128::from(*byte));
    i64::try_from(all).ok()
}

/// 同 [`number`]，不会是负的。
fn length(bytes: &[u8]) -> Option<u64> {
    u64::try_from(number(bytes)?).ok()
}

/// 校验和：它自己的 8 个字节当空格算。
fn sound(block: &[u8; BLOCK]) -> bool {
    let sum = |part: &[u8]| part.iter().map(|byte| i64::from(*byte)).sum::<i64>();
    let all = sum(&block[..148]) + 8 * 32 + sum(&block[156..]);
    number(&block[148..156]) == Some(all)
}

/// 写在头里的几段：各 12 个字节的「从哪起」「多长」。
fn spans(bytes: &[u8]) -> impl Iterator<Item = (u64, u64)> {
    let written = bytes
        .as_chunks::<24>()
        .0
        .iter()
        .take_while(|one| one[12] != 0);
    let one = |bytes| length(bytes).unwrap_or(u64::MAX);
    written.map(move |span| (one(&span[..12]), one(&span[12..])))
}

/// 写成 `从哪起,多长,从哪起,多长…` 的几段。
fn paired<'a>(numbers: impl Iterator<Item = &'a [u8]>) -> Vec<(u64, u64)> {
    let mut numbers = numbers.map(|text| whole(text).unwrap_or(u64::MAX));
    std::iter::from_fn(|| numbers.next().zip(numbers.next())).collect()
}

/// 写在内容开头的几段：一行一个数，头一个是有几段，补齐到一块。读到后面就是内容。
fn written(input: &mut Input) -> Reply<Vec<(u64, u64)>> {
    let mut all = Vec::new();
    let (mut lines, mut wanted) = (0, 1);
    while lines < wanted {
        let block = input.block()?.ok_or_else(broken)?;
        if all.is_empty() {
            let count = leading(&block, 10).and_then(|count| usize::try_from(count).ok());
            let count = count.filter(|count| *count <= SPANS_MAX);
            wanted = count.ok_or_else(broken)? * 2 + 1;
        }
        lines += block.iter().filter(|byte| **byte == b'\n').count();
        all.extend_from_slice(&block);
        // 一个数最多 20 位
        if all.len() > wanted * 32 + BLOCK {
            return Err(broken());
        }
    }
    let numbers = all.split(|byte| *byte == b'\n').take(wanted).skip(1);
    Ok(paired(numbers))
}

type Notes = HashMap<String, Vec<u8>>;

/// `长度 名=值\n` 一条条的，放进 `notes`。
fn read_notes(mut bytes: &[u8], notes: &mut Notes) -> Reply<()> {
    // 最早的写法：稀疏文件的一段是两条，名字都一样
    let mut pairs: Vec<&[u8]> = Vec::new();
    while !bytes.is_empty() {
        let space = bytes.iter().position(|byte| *byte == b' ');
        let space = space.ok_or_else(broken)?;
        let length = leading(&bytes[..space], 10).filter(|length| *length > 0);
        let length = usize::try_from(length.ok_or_else(broken)?).unwrap_or(usize::MAX);
        let line = &bytes[..length.min(bytes.len())];
        // 末尾是换行
        let line = line.get(space + 1..line.len().min(length - 1));
        let line = line.unwrap_or_default();
        let equal = line.iter().position(|byte| *byte == b'=');
        let (name, value) = match equal {
            Some(at) => (&line[..at], &line[at + 1..]),
            None => (&[][..], line),
        };
        if matches!(name, b"GNU.sparse.offset" | b"GNU.sparse.numbytes") {
            pairs.push(value);
        }
        // 别的没用上，不留：一本里能写很多个
        if let Some(name) = NOTED.into_iter().find(|noted| noted.as_bytes() == name) {
            notes.insert(name.to_string(), value.to_vec());
        }
        bytes = bytes.get(length..).unwrap_or_default();
    }
    if !pairs.is_empty() {
        notes.insert("GNU.sparse.map".to_string(), pairs.join(&b','));
    }
    Ok(())
}

/// 写着的修改时间，秒 → 毫秒；1970 年以前的、大得不像时间的当不知道，是 0。
fn millis(seconds: f64) -> u64 {
    let known = (0.0..1e12).contains(&seconds);
    if known {
        (seconds * 1000.0).round() as u64
    } else {
        0
    }
}

pub fn index(source: &Path) -> Reply<Tree> {
    let mut input = Input::open(source)?;
    let mut tree = Tree::new();
    let mut at = 0u64;
    let mut shared = Notes::new();
    let mut own = Notes::new();
    loop {
        if cancelled() {
            return Err(RpcError::cancelled());
        }
        let block = match input.block()? {
            Some(block) => block,
            // 末尾是两块空的；没有的也认
            None if at > 0 => return Ok(tree),
            None => return Err(broken()),
        };
        at += BLOCK as u64;
        if block == [0; BLOCK] {
            return Ok(tree);
        }
        if !sound(&block) {
            return Err(broken());
        }
        let known = |name: &str| (own.get(name).or_else(|| shared.get(name))).map(Vec::as_slice);
        let size = match known("size") {
            Some(size) => whole(size),
            None => length(&block[124..136]),
        };
        let size = size.ok_or_else(broken)?;
        let padded = (size.checked_next_multiple_of(BLOCK as u64)).ok_or_else(broken)?;
        let kind = if block[156] == 0 { b'0' } else { block[156] };
        if matches!(kind, b'x' | b'g' | b'L' | b'K') {
            if size > NOTE_MAX {
                return Err(broken());
            }
            let mut note = vec![0; padded as usize];
            if (fill(&mut input, &mut note).map_err(said)? as u64) < size {
                return Err(broken());
            }
            note.truncate(size as usize);
            at += padded;
            match kind {
                b'g' => read_notes(&note, &mut shared)?,
                b'x' => read_notes(&note, &mut own)?,
                b'L' => drop(own.insert("path".to_string(), field(&note).to_vec())),
                _ => drop(own.insert("linkpath".to_string(), field(&note).to_vec())),
            }
            continue;
        }

        // `size` 是存着的有多长，`full` 是读出来有多长
        let (mut full, mut found) = (Some(size), None);
        if kind == b'S' {
            full = length(&block[483..495]);
            let mut all: Vec<_> = spans(&block[386..482]).collect();
            // 头里放不下的接着写在后面几块里
            let mut more = block[482];
            while more != 0 {
                let rest = input.block()?.ok_or_else(broken)?;
                at += BLOCK as u64;
                if all.len() > SPANS_MAX {
                    return Err(broken());
                }
                all.extend(spans(&rest[..504]));
                more = rest[504];
            }
            found = Some(all);
        } else if let Some(map) = known("GNU.sparse.map") {
            full = known("GNU.sparse.size").and_then(whole);
            found = Some(paired(map.split(|byte| *byte == b',')));
        } else if known("GNU.sparse.major").is_some() {
            full = known("GNU.sparse.realsize").and_then(whole);
            found = Some(Vec::new());
        }
        let full = full.ok_or_else(broken)?;
        let place = Place {
            offset: at,
            sparse: found.map(|spans| Sparse {
                spans,
                kept: size,
                inside: known("GNU.sparse.major").is_some(),
            }),
        };

        let short = field(&block[..100]);
        let path = match (known("GNU.sparse.name").or(known("path")), &block[257..263]) {
            (Some(path), _) => text(path),
            (None, b"ustar\0") if block[345] != 0 => {
                text(&[field(&block[345..500]), short].join(&b'/'))
            }
            _ => text(short),
        };
        let mtime = match known("mtime") {
            Some(mtime) => {
                let mtime = std::str::from_utf8(mtime).unwrap_or_default();
                mtime.trim().parse().unwrap_or(0.0)
            }
            None => number(&block[136..148]).unwrap_or(0) as f64,
        };
        let mode = number(&block[100..108]).unwrap_or(0) as u32 & 0o7777;
        let link = || text(known("linkpath").unwrap_or(field(&block[157..257])));
        let node = match kind {
            b'5' => Some(Kind::Dir(Default::default())),
            b'0' if path.ends_with('/') => Some(Kind::Dir(Default::default())),
            b'0' | b'7' | b'S' => Some(Kind::File {
                size: full,
                body: Body::Tar(place),
            }),
            b'2' => Some(Kind::Link {
                to: link(),
                hard: false,
            }),
            // 从压缩包的根算起
            b'1' => Some(Kind::Link {
                to: link().trim_start_matches('/').to_string(),
                hard: true,
            }),
            // 设备、管道没有内容，不列
            _ => None,
        };
        if let Some(node) = node {
            tree.put(&path, millis(mtime), mode, node)?;
        }
        // 链接、目录的长度有的写着，后面没有内容
        let bare = matches!(kind, b'1' | b'2' | b'5' | b'6') && known("size").is_none();
        own.clear();
        if !bare {
            input.skip(padded, &|_, _| ())?;
            at = at.checked_add(padded).ok_or_else(broken)?;
        }
    }
}

/// 取一个文件的内容；`size` 是读出来有多长。
pub fn read(source: &Path, place: &Place, size: u64, passed: Passed) -> Reply<Box<dyn Read>> {
    let mut input = Input::open(source)?;
    input.skip(place.offset, passed)?;
    let Some(sparse) = &place.sparse else {
        return Ok(Box::new(input.take(size)));
    };
    let spans = match sparse.inside {
        true => written(&mut input)?,
        false => sparse.spans.clone(),
    };
    let (mut at, mut left) = (0, sparse.kept);
    for (from, length) in &spans {
        let end = from.checked_add(*length).filter(|end| *end <= size);
        let rest = left.checked_sub(*length);
        let (Some(end), Some(rest)) = (end.filter(|_| *from >= at), rest) else {
            return Err(broken());
        };
        (at, left) = (end, rest);
    }
    Ok(Box::new(Spread {
        input,
        spans: spans.into_iter(),
        at: 0,
        size,
        hole: 0,
        kept: 0,
    }))
}

/// 读稀疏文件：存着的几段照位置放，中间是 0。
struct Spread {
    input: Input,
    spans: std::vec::IntoIter<(u64, u64)>,
    /// 手上这一段到第几个字节为止
    at: u64,
    size: u64,
    /// 手上这一段还差多少个 0，再是存着的多少
    hole: u64,
    kept: u64,
}

impl Read for Spread {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.hole == 0 && self.kept == 0 {
            // 最后一段后面的也是 0
            let next = self.spans.next();
            let (from, length) = match next {
                Some(span) => span,
                None if self.at < self.size => (self.size, 0),
                None => return Ok(0),
            };
            (self.hole, self.kept) = (from - self.at, length);
            self.at = from + length;
        }
        if self.hole > 0 {
            let count = self.hole.min(buffer.len() as u64);
            buffer[..count as usize].fill(0);
            self.hole -= count;
            return Ok(count as usize);
        }
        let read = (&mut self.input).take(self.kept).read(buffer)?;
        self.kept -= read as u64;
        Ok(read)
    }
}
