//! 没有地方可下载的技能（从文件夹来的，和来源的提交号不知道的）：正文由有的那台主机给。
//!
//! 换不上时记下缺哪一份（[`Lib::unpacked`]），照账上的摘要认；交换的时候说缺什么（[`Lib::lacks`]），对方一次给一截
//! （[`Lib::give`]），慢线路上也不拖住别的。收齐了（[`Lib::take_in`]）核对摘要，再换上去（[`super::sync`]）。
//! 缺的只记在内存里：常驻进程重新启动以后从头要。

use std::io::{Read as _, Write as _};

use fr_core::b64;
use fr_core::sync::Piece;

use super::sync::tree_of;
use super::*;
use crate::replica::homes::Held;

/// 一次最多给这么多（打好的包）
const PIECE: usize = 1 << 20;
/// 等这么久还没有收到，写出原因
const WAIT: Duration = Duration::from_secs(60);

/// 程序运行时留下的、各台各有各的：不算正文，不传，收的时候也不碰。
const LITTER: [&str; 8] = [
    "__pycache__",
    "node_modules",
    ".venv",
    "venv",
    ".pytest_cache",
    ".DS_Store",
    "Thumbs.db",
    "desktop.ini",
];

#[derive(Default)]
pub(super) struct Packs {
    /// 要的，按摘要
    lacks: BTreeMap<String, Lack>,
    /// 刚打的一包（摘要、内容），接着给下一截
    made: Option<(String, String)>,
}

/// 缺的一份收到哪了。
struct Lack {
    since: Instant,
    /// [`Piece::of`]
    of: String,
    got: String,
    whole: bool,
    /// 收齐了，可是用不了
    bad: String,
}

pub(super) fn litter(file: &str) -> bool {
    file.split('/').any(|part| LITTER.contains(&part))
}

/// 算正文的那几个文件。
pub(super) fn plain(files: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    (files.iter())
        .filter(|(file, _)| !litter(file))
        .map(|(file, sum)| (file.clone(), sum.clone()))
        .collect()
}

/// `dir` 里的打成一包：头一行写各个文件的路径、大小、能不能执行，后面挨着放内容。和 `tree` 不是一份的是 None。
fn pack(dir: &Path, tree: &str) -> Option<String> {
    let (mut list, mut body, mut sums) = (Vec::new(), Vec::new(), BTreeMap::new());
    for item in tree::walk(dir, false).ok()? {
        if litter(&item.relative) {
            continue;
        }
        if item.kind != tree::Kind::File {
            return None;
        }
        let bytes = std::fs::read(&item.path).ok()?;
        if (body.len() + bytes.len()) as u64 > api::ALL_MOST {
            return None;
        }
        // Windows 上看不出能不能执行，照开头的 `#!` 认
        let run = tree::executable(&item.path) || bytes.starts_with(b"#!");
        sums.insert(item.relative.clone(), sum(&bytes));
        list.push((item.relative, bytes.len() as u64, run));
        body.extend(bytes);
    }
    if tree_of(&sums) != tree {
        return None;
    }
    let mut out = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    writeln!(out, "{}", json!(list)).ok()?;
    out.write_all(&body).ok()?;
    Some(b64::encode(&out.finish().ok()?))
}

/// 拆到 `to` 里。不是 `tree` 那一份、有写不了的文件名的不要。
fn unpack(text: &str, tree: &str, to: &Path) -> Result<(), String> {
    let bad = || tr("内容无法识别").to_string();
    let packed = b64::decode(text).ok_or_else(bad)?;
    let mut all = Vec::new();
    // 头一行也占地方
    let most = api::ALL_MOST + (4 << 20);
    (flate2::read::DeflateDecoder::new(packed.as_slice()).take(most))
        .read_to_end(&mut all)
        .map_err(|_| bad())?;
    let end = all.iter().position(|byte| *byte == b'\n').ok_or_else(bad)?;
    let list: Vec<(String, u64, bool)> = serde_json::from_slice(&all[..end]).map_err(|_| bad())?;
    let sizes: Vec<(String, u64)> = (list.iter())
        .map(|(file, size, _)| (file.clone(), *size))
        .collect();
    if let Some(why) = api::unfit(&sizes) {
        return Err(why);
    }
    let mut rest = &all[end + 1..];
    for (file, size, run) in &list {
        let (bytes, after) = rest.split_at_checked(*size as usize).ok_or_else(bad)?;
        rest = after;
        let at = to.join(file);
        std::fs::create_dir_all(at.parent().unwrap_or(to)).map_err(|err| err.to_string())?;
        std::fs::write(&at, bytes).map_err(|err| err.to_string())?;
        if *run {
            tree::set_executable(&at);
        }
    }
    match sums(to)? {
        files if tree_of(&files) == tree && files.contains_key(FILE) => Ok(()),
        _ => Err(bad()),
    }
}

impl Lib {
    /// 缺的几份，各收到多少了。
    pub fn lacks(&self) -> BTreeMap<String, u64> {
        (self.packs.locked().lacks.iter())
            .filter(|(_, lack)| !lack.whole)
            .map(|(tree, lack)| (tree.clone(), lack.got.len() as u64))
            .collect()
    }

    /// 只缺这几份：别的不用要了，收到的也放掉。
    pub fn lack_only(&self, trees: &BTreeSet<String>) {
        (self.packs.locked().lacks).retain(|tree, _| trees.contains(tree));
    }

    /// 别的主机缺的，这台有的给一截。
    pub fn give(&self, lacks: &BTreeMap<String, u64>) -> BTreeMap<String, Piece> {
        let mut left = PIECE;
        let mut given = BTreeMap::new();
        for (tree, at) in lacks {
            let mut packs = self.packs.locked();
            if packs.made.as_ref().is_none_or(|(made, _)| made != tree) {
                let Some(text) = self.packed(tree) else {
                    continue;
                };
                packs.made = Some((tree.clone(), text));
            }
            let Some((_, text)) = &packs.made else {
                continue;
            };
            let at = usize::try_from(*at).unwrap_or(usize::MAX).min(text.len());
            // 对方收着的是别处打的包，比这一包长：从头来
            let at = if at == text.len() { 0 } else { at };
            let end = text.len().min(at + left);
            left -= end - at;
            let piece = Piece {
                of: sum(text.as_bytes()),
                at: at as u64,
                all: text.len() as u64,
                text: text[at..end].to_string(),
            };
            let done = end == text.len();
            given.insert(tree.clone(), piece);
            if done {
                packs.made = None;
            }
            if left == 0 {
                break;
            }
        }
        given
    }

    /// 正文的摘要是 `tree` 的那个，打成一包。
    fn packed(&self, tree: &str) -> Option<String> {
        let skills = self.kept.locked().get().skills.clone();
        (skills.iter())
            .filter(|one| one.asked.is_none())
            .filter(|one| tree_of(&plain(&one.files)) == tree)
            // 用户改过的，来源里的原样在另一处
            .find_map(|one| {
                pack(&self.body(one), tree).or_else(|| pack(&self.base(&one.name), tree))
            })
    }

    /// 收下别的主机给的；回有没有收齐了的。
    pub fn take_in(&self, pieces: &BTreeMap<String, Piece>) -> bool {
        let mut whole = false;
        let mut packs = self.packs.locked();
        for (tree, piece) in pieces {
            let Some(lack) = packs.lacks.get_mut(tree).filter(|lack| !lack.whole) else {
                continue;
            };
            if lack.of != piece.of {
                (lack.of, lack.got) = (piece.of.clone(), String::new());
            }
            // 压缩以后不会比上限大多少
            let sane = piece.all <= api::ALL_MOST * 3 / 2;
            if !sane || piece.at != lack.got.len() as u64 {
                continue;
            }
            lack.got.push_str(&piece.text);
            lack.since = Instant::now();
            lack.whole = lack.got.len() as u64 >= piece.all;
            whole |= lack.whole;
        }
        whole
    }

    /// 收齐了的拆开放在一边；没收齐的记下来，交换的时候要。
    pub(super) fn unpacked(&self, tree: &str) -> Result<source::Staged, Held> {
        let text = {
            let mut packs = self.packs.locked();
            let lack = packs.lacks.entry(tree.to_string()).or_insert_with(|| Lack {
                since: Instant::now(),
                of: String::new(),
                got: String::new(),
                whole: false,
                bad: String::new(),
            });
            match lack {
                lack if !lack.bad.is_empty() => return Err(Held::Failed(lack.bad.clone())),
                lack if lack.whole => lack.got.clone(),
                lack if lack.since.elapsed() < WAIT => return Err(Held::Busy),
                _ => return Err(Held::Failed(tr("尚未收到内容").into())),
            }
        };
        let staged = source::Staged::new(&self.root.join("skills-new"));
        match unpack(&text, tree, staged.dir()) {
            Ok(()) => Ok(staged),
            Err(why) => {
                if let Some(lack) = self.packs.locked().lacks.get_mut(tree) {
                    (lack.bad, lack.got) = (why.clone(), String::new());
                }
                Err(Held::Failed(why))
            }
        }
    }
}
