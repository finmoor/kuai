//! 看改动时两版各转一次预览再比（[`fr_core::preview_diff`]）：表格比格子（[`sheets`]），文字比行。转换还是
//! `[[preview]]` 的那个插件做，它不知道有两版。

mod sheets;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::Result;
use fr_core::i18n;
use fr_core::i18n::tr;
use fr_core::preview::{Format, Preview, Purpose};
use fr_core::preview_diff::{Ask, Change, Compared, State, Version};
use fr_core::protocol::{ApiError, ErrorCode};
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline, group_diff_ops};

use super::Native;
use crate::repo;
use crate::sync::LockExt as _;

/// 转好的留这么久：来回切换不用重转
const KEEP: Duration = Duration::from_secs(180);
/// 最多留几份
const KEPT: usize = 12;
/// 仓库里的一版最多取这么大，和直接打开文件时各插件的上限差不多
const SIZE: u64 = 256 << 20;
/// 比文字最多用这么久，到了时间剩下的算改了
const BUDGET: Duration = Duration::from_secs(2);
/// 补丁里改动的上下各带几行
const CONTEXT: usize = 3;

#[derive(Default)]
pub(super) struct Compare {
    /// 转好的：是哪一份（对象号，或文件的路径、时间、大小）、给谁看的、由谁转的 → 结果
    kept: Mutex<Vec<(String, Instant, Arc<Preview>)>>,
    /// 仓库里的一版写成文件放在哪
    dir: Mutex<Option<PathBuf>>,
}

impl Compare {
    /// 写出来的文件放在 `root`（`~/.kuai`）下；上次留下的删掉。
    pub fn load(&self, root: &Path) {
        let dir = root.join("run").join("compare");
        let _ = std::fs::remove_dir_all(&dir);
        *self.dir.locked() = Some(dir);
    }

    pub fn sweep(&self) {
        (self.kept.locked()).retain(|(_, at, _)| at.elapsed() < KEEP);
    }

    fn get(&self, key: &str) -> Option<Arc<Preview>> {
        let mut kept = self.kept.locked();
        kept.retain(|(_, at, _)| at.elapsed() < KEEP);
        let found = kept.iter_mut().find(|one| one.0 == key)?;
        found.1 = Instant::now();
        Some(found.2.clone())
    }

    fn put(&self, key: String, preview: Arc<Preview>) {
        let mut kept = self.kept.locked();
        kept.retain(|one| one.0 != key);
        while kept.len() >= KEPT {
            let oldest = (0..kept.len()).min_by_key(|&at| kept[at].1).unwrap_or(0);
            kept.swap_remove(oldest);
        }
        kept.push((key, Instant::now(), preview));
    }
}

/// 写出来的一版，用完就删。
struct Taken(PathBuf);

impl Drop for Taken {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// 一版转成了什么：没有这个文件、转成了、转不了（原因）。
enum Side {
    Missing,
    Shown(Arc<Preview>),
    Failed(anyhow::Error),
}

impl Side {
    fn shown(&self) -> Option<&Arc<Preview>> {
        match self {
            Side::Shown(preview) => Some(preview),
            _ => None,
        }
    }

    fn version(&self) -> Version {
        match self {
            Side::Missing => Version {
                state: State::Missing,
                ..Version::default()
            },
            Side::Failed(err) => Version {
                state: State::Failed,
                why: ApiError::from_anyhow(err).message,
                ..Version::default()
            },
            Side::Shown(preview) => Version {
                state: State::Shown,
                why: String::new(),
                format: preview.format,
                by: preview.by.clone(),
                cut: cut(preview),
                note: preview.note(),
            },
        }
    }
}

fn cut(preview: &Preview) -> bool {
    preview.cut
        || preview.more_sheets > 0
        || preview.pages_shown < preview.pages
        || (preview.sheets.iter()).any(|sheet| sheet.more > 0 || sheet.more_cols > 0)
}

impl Native {
    /// `fs.preview.diff`：一个文件的两版转成能画的，比出改动。
    pub fn preview_diff(&self, ask: &Ask) -> Result<Compared> {
        let [old, new] = repo::versions(ask)?;
        if old.0.is_none() && new.0.is_none() {
            return Err(ApiError::new(ErrorCode::NotFound, tr("文件不存在")).into());
        }
        let openers = self.0.plugins.openers();
        let opens = |path: &str| openers.of("preview", path).is_some();
        if ![&old, &new]
            .iter()
            .any(|(at, path)| at.is_some() && opens(path))
        {
            let message = tr("没有可预览此类文件的插件");
            return Err(ApiError::new(ErrorCode::Unsupported, message).into());
        }
        // 只改了权限、改了名字：内容是同一份
        let same_blob = matches!(
            (&old.0, &new.0),
            (Some(repo::Version::Stored { id: a, .. }), Some(repo::Version::Stored { id: b, .. })) if a == b
        );
        let sides = self.sides(&ask.repo, [&old, &new], Purpose::View);
        let mut done = Compared {
            old: sides[0].version(),
            new: sides[1].version(),
            ..Compared::default()
        };
        let (Some(a), Some(b)) = (sides[0].shown(), sides[1].shown()) else {
            done.only = (sides.iter().find_map(Side::shown)).map(|one| Preview::clone(one));
            return Ok(done);
        };
        if same_blob && a == b {
            done.same = true;
            return Ok(done);
        }
        // 显示的一样，文件不一定一样
        let differs = |done: &mut Compared| {
            if done.same && !same_blob && self.touched(&ask.repo, [&old, &new]) {
                done.said = match done.old.cut || done.new.cut {
                    true => tr("已比较的部分无变化，文件的其他部分已更改"),
                    false => tr("显示的内容无变化，文件已更改（可能是公式、格式或图片）"),
                }
                .to_string();
            }
        };
        if a.format == Format::Sheets && b.format == Format::Sheets {
            done.sheets = sheets::compare(a, b);
            done.same = done.sheets.iter().all(|sheet| sheet.state == Change::Same);
            if done.same {
                done.sheets.clear();
            }
            differs(&mut done);
            return Ok(done);
        }
        // 网页比源码看不懂：另要一份给 AI 程序读的，那是文字
        let texts = match [a, b].iter().any(|one| one.format == Format::Html) {
            true => self.sides(&ask.repo, [&old, &new], Purpose::Agent),
            false => sides,
        };
        for (version, side) in [&mut done.old, &mut done.new].into_iter().zip(&texts) {
            if version.state == State::Shown {
                *version = side.version();
            }
        }
        let (Some(a), Some(b)) = (texts[0].shown(), texts[1].shown()) else {
            done.only = (texts.iter().find_map(Side::shown)).map(|one| Preview::clone(one));
            return Ok(done);
        };
        done.patch = patch((&old.1, &a.plain(), cut(a)), (&new.1, &b.plain(), cut(b)));
        done.same = done.patch.is_empty();
        differs(&mut done);
        Ok(done)
    }

    /// 两版的文件本身不一样；只差换行符的不算，读不了的当作一样。
    fn touched(&self, repo: &str, versions: [&(Option<repo::Version>, String); 2]) -> bool {
        let read = |(at, path): &(Option<repo::Version>, String)| match at.as_ref()? {
            repo::Version::File(file) => std::fs::read(file).ok(),
            repo::Version::Stored { object, .. } => {
                let taken = self.take(repo, object, &extension(path)).ok()?;
                std::fs::read(&taken.0).ok()
            }
        };
        let [Some(old), Some(new)] = versions.map(read) else {
            return false;
        };
        let lines = |bytes: &[u8]| -> Vec<u8> {
            (bytes.iter().enumerate())
                .filter(|(at, byte)| **byte != b'\r' || bytes.get(at + 1) != Some(&b'\n'))
                .map(|(_, byte)| *byte)
                .collect()
        };
        old != new && (old.contains(&0) || new.contains(&0) || lines(&old) != lines(&new))
    }

    /// 仓库里的一版写成文件。
    fn take(&self, repo: &str, object: &str, extension: &str) -> Result<Taken> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = self.0.compare.dir.locked().clone().unwrap_or_else(|| {
            std::env::temp_dir().join(format!("kuaid-compare-{}", std::process::id()))
        });
        super::archives::make_private(&dir)?;
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let taken = Taken(dir.join(format!("{}-{n}{extension}", std::process::id())));
        if !repo::save_version(repo, object, &taken.0, SIZE)? {
            let message = tr("文件过大，无法预览");
            return Err(ApiError::new(ErrorCode::Failed, message).into());
        }
        Ok(taken)
    }

    /// 两版各转一次，同时转。
    fn sides(
        &self,
        repo: &str,
        versions: [&(Option<repo::Version>, String); 2],
        purpose: Purpose,
    ) -> [Side; 2] {
        let lang = i18n::lang();
        let side = |(at, path): &(Option<repo::Version>, String)| {
            let _lang = i18n::scoped(Some(lang));
            match at {
                None => Side::Missing,
                Some(at) => match self.version_preview(repo, at, path, purpose) {
                    Ok(preview) => Side::Shown(preview),
                    Err(err) => Side::Failed(err),
                },
            }
        };
        std::thread::scope(|scope| {
            let old = scope.spawn(|| side(versions[0]));
            let new = side(versions[1]);
            let old = old.join().unwrap_or_else(|_| {
                Side::Failed(ApiError::new(ErrorCode::Failed, tr("无法预览此文件")).into())
            });
            [old, new]
        })
    }

    fn version_preview(
        &self,
        repo: &str,
        at: &repo::Version,
        path: &str,
        purpose: Purpose,
    ) -> Result<Arc<Preview>> {
        let by = (self.0.plugins.openers().of("preview", path)).map(|one| one.key());
        let which = match at {
            repo::Version::Stored { id, .. } => id.clone(),
            repo::Version::File(file) => {
                let stamp = |meta: std::fs::Metadata| {
                    let time = (meta.modified().ok())
                        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                        .unwrap_or_default();
                    (time.as_nanos(), meta.len())
                };
                // SQLite 刚提交的先写在旁边的 `-wal` 里，文件本身没动
                let mut wal = file.clone().into_os_string();
                wal.push("-wal");
                let wal = std::fs::metadata(wal).ok().map(stamp);
                let own = stamp(std::fs::metadata(file)?);
                format!("{}\n{own:?}\n{wal:?}", file.display())
            }
        };
        let extension = extension(path);
        // 插件照说的语言写自己加的字
        let key = format!(
            "{which}\n{extension}\n{purpose:?}\n{}\n{:?}",
            by.unwrap_or_default(),
            i18n::lang()
        );
        if let Some(kept) = self.0.compare.get(&key) {
            return Ok(kept);
        }
        let preview = match at {
            repo::Version::File(file) => self.preview_file(file, purpose, &[])?,
            repo::Version::Stored { object, .. } => {
                let taken = self.take(repo, object, &extension)?;
                self.preview_file(&taken.0, purpose, &[])?
            }
        };
        let preview = Arc::new(preview);
        self.0.compare.put(key, preview.clone());
        Ok(preview)
    }
}

/// 路径的扩展名，带着点：插件照它认是哪种文件。
fn extension(path: &str) -> String {
    (Path::new(path).extension().and_then(|ext| ext.to_str()))
        .filter(|ext| ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
        .map_or(String::new(), |ext| format!(".{ext}"))
}

/// 两份文字（路径、内容、没给全）比成一份补丁；没有差别的是空的。
fn patch(old: (&str, &str, bool), new: (&str, &str, bool)) -> String {
    let olds: Vec<&str> = old.1.lines().collect();
    let news: Vec<&str> = new.1.lines().collect();
    let end = Instant::now() + BUDGET;
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &olds, &news, Some(end));
    let mut pairs: Vec<sheets::Pair> = Vec::new();
    for op in &ops {
        match *op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => pairs.extend((0..len).map(|at| (Some(old_index + at), Some(new_index + at)))),
            _ => {
                pairs.extend(op.old_range().map(|at| (Some(at), None)));
                pairs.extend(op.new_range().map(|at| (None, Some(at))));
            }
        }
    }
    // 没给全的，末尾那几行不知道是不是真的没有
    let gone = sheets::unsure(&mut pairs, (olds.len(), news.len()), (old.2, new.2));
    let (olds, news) = (
        &olds[..olds.len() - gone.0 as usize],
        &news[..news.len() - gone.1 as usize],
    );
    let ops = match gone {
        (0, 0) => ops,
        _ => capture_diff_slices_deadline(Algorithm::Myers, olds, news, Some(end)),
    };
    if ops.iter().all(|op| matches!(op, DiffOp::Equal { .. })) {
        return String::new();
    }
    let mut out = format!(
        "diff --git a/{0} b/{1}\n--- a/{0}\n+++ b/{1}\n",
        old.0, new.0
    );
    for group in group_diff_ops(ops, CONTEXT) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let span = |start: usize, end: usize| match end - start {
            // 没有行的写它前面那一行
            0 => format!("{start},0"),
            len => format!("{},{len}", start + 1),
        };
        out.push_str(&format!(
            "@@ -{} +{} @@\n",
            span(first.old_range().start, last.old_range().end),
            span(first.new_range().start, last.new_range().end)
        ));
        let mut write = |mark: char, lines: &[&str]| {
            for line in lines {
                out.push(mark);
                out.push_str(line);
                out.push('\n');
            }
        };
        for op in &group {
            match op {
                DiffOp::Equal { .. } => write(' ', &olds[op.old_range()]),
                _ => {
                    write('-', &olds[op.old_range()]);
                    write('+', &news[op.new_range()]);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::patch::LineKind;

    #[test]
    fn 文字比成补丁() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\n";
        let new = "a\nb\nC\nd\ne\nf\ng\nh\ni\nj\nk\nl\n";
        assert_eq!(patch(("x.docx", old, false), ("x.docx", old, false)), "");
        let files = fr_core::patch::parse(
            patch(("老 x.docx", old, false), ("x.docx", new, false)).as_bytes(),
        );
        let hunks = &files[0].hunks;
        assert_eq!(hunks.len(), 2);
        let lines: Vec<(LineKind, &[u8])> = (hunks[0].lines.iter())
            .map(|line| (line.kind, line.content.as_slice()))
            .collect();
        assert_eq!(lines[2], (LineKind::Removed, b"c".as_slice()));
        assert_eq!(lines[3], (LineKind::Added, b"C".as_slice()));
        assert_eq!(
            hunks[1].lines.last().map(|line| (line.kind, line.new_no)),
            Some((LineKind::Added, Some(12)))
        );
        // 空的变成有字的
        let files = fr_core::patch::parse(patch(("x", "", false), ("x", "a\n", false)).as_bytes());
        assert_eq!(files[0].hunks[0].lines.len(), 1);
    }

    #[test]
    fn 没给全的末尾不算改动() {
        let line = |n: usize| format!("{n}\n");
        let old: String = (1..=10).map(line).collect();
        // 前面多了一行，只给到第十行：旧的最后一行不是删掉了
        let new: String = std::iter::once(0).chain(1..=9).map(line).collect();
        let shown = patch(("x", &old, true), ("x", &new, true));
        assert!(
            shown.contains("+0\n") && !shown.contains("-10\n"),
            "{shown}"
        );
        let shown = patch(("x", &old, false), ("x", &new, false));
        assert!(shown.contains("-10\n"), "{shown}");
    }
}
