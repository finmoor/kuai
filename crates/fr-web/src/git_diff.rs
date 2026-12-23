//! 一份改动（`repo.diff` 读来的补丁）：拆成界面要画的行，标出一行里具体改了哪几个词；按块、按行
//! 暂存、取消暂存、丢弃时拼请求（kuaid 照 `rev` 核对还是这一份）。
//!
//! 行内差异照电脑版（`fr-git` 的 `inline_diff.rs`）：一块里连着的几行删除后面紧跟几行增加，按顺序
//! 一一配对，每一对按词比；差得太多（共同的部分不到四分之一）不标。

use std::collections::HashSet;
use std::ops::Range;

use anyhow::{Result, bail};
use fr_core::diff::Status;
use fr_core::i18n::tr;
use fr_core::patch::{self, FileDiff, LineKind};
use fr_core::repo::{DiffAsk, DiffResult};
use fr_core::write::{self, ApplyAction, Write, WriteAsk};
use serde::Serialize;
use similar::{Algorithm, DiffOp, capture_diff_slices};

use crate::start::Call;

/// 一行最多显示这么多字符，超长的行（压缩过的 js）后面截掉；生成补丁用的是原样字节，不受影响
const MAX_CHARS: usize = 4000;
/// 一行超过这么多字节就不比行内差异
const MAX_LINE: usize = 1000;
/// 两行共同的部分占不到这个比例就不标
const MIN_SIMILARITY: f32 = 0.25;
/// 一份改动最多给这么多对行算行内差异
const MAX_INLINE_PAIRS: usize = 2000;

/// 头部里值得显示的行
const SHOWN_HEADERS: [&[u8]; 10] = [
    b"old mode",
    b"new mode",
    b"new file mode",
    b"deleted file mode",
    b"rename from",
    b"rename to",
    b"copy from",
    b"copy to",
    b"similarity index",
    b"Binary files",
];

/// 读来的一份改动。
pub struct DiffState {
    ask: DiffAsk,
    result: DiffResult,
    /// 和 `result.files` 一一对着；没给内容的（太大）是空的
    files: Vec<FileDiff>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiffView {
    pub files: Vec<FileView>,
    /// 补丁太大，后面的文件没给
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileView {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: Status,
    pub binary: bool,
    pub submodule: bool,
    /// 合并冲突的组合 diff
    pub combined: bool,
    pub added: u32,
    pub removed: u32,
    /// 太大，内容没给：要写的那句话（不能说成没有改动）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub omitted: Option<String>,
    /// 能按块、按行操作
    pub editable: bool,
    /// 头部里值得显示的行（改名、权限、二进制）
    pub meta: Vec<String>,
    pub hunks: Vec<HunkView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HunkView {
    /// `@@ -10,7 +10,8 @@`
    pub range: String,
    /// 所在的函数
    pub section: String,
    /// 改动的行数
    pub changed: usize,
    pub lines: Vec<LineView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LineView {
    /// ` `、`+`、`-`
    pub k: char,
    /// 旧的一侧、新的一侧的行号
    #[serde(skip_serializing_if = "Option::is_none")]
    pub o: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n: Option<u32>,
    pub t: String,
    /// 一行里改了的几段：`[起, 止]`，按 UTF-16 的位置（浏览器里字符串的下标）
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub m: Vec<[u32; 2]>,
    /// 文件末尾没有换行
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub nonl: bool,
}

/// 按块、按行写之前要知道的：调什么、要不要先问。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ApplyPlan {
    pub call: Call,
    /// 动了几行
    pub count: usize,
    /// 丢弃要先确认：标题、说明
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm: Option<[String; 2]>,
    /// 做完以后说的（丢弃）
    #[serde(skip_serializing_if = "String::is_empty")]
    pub done: String,
}

/// 两版预览的文字比出来的补丁：只看，不能按块、按行操作。
pub fn text_view(patch: &str) -> DiffView {
    let mut budget = MAX_INLINE_PAIRS;
    let files = (patch::parse(patch.as_bytes()).iter())
        .map(|file| {
            let hunks: Vec<HunkView> = (file.hunks.iter())
                .map(|hunk| hunk_view(hunk, &mut budget))
                .collect();
            let count = |kind: char| {
                let lines = hunks.iter().flat_map(|hunk| &hunk.lines);
                lines.filter(|line| line.k == kind).count() as u32
            };
            FileView {
                path: String::new(),
                old_path: None,
                status: Status::Modified,
                binary: false,
                submodule: false,
                combined: false,
                added: count('+'),
                removed: count('-'),
                omitted: None,
                editable: false,
                meta: Vec::new(),
                hunks,
            }
        })
        .collect();
    DiffView {
        files,
        truncated: false,
    }
}

impl DiffState {
    /// `ask`：问的时候带的参数；`result`、`payload`：`repo.diff` 的结果和载荷。
    pub fn new(ask: DiffAsk, result: DiffResult, payload: &[u8]) -> DiffState {
        let files = (result.files.iter())
            .map(|file| {
                let (start, end) = (file.start as usize, (file.start + file.len) as usize);
                (payload.get(start..end))
                    .and_then(|part| patch::parse(part).into_iter().next())
                    .unwrap_or_default()
            })
            .collect();
        DiffState { ask, result, files }
    }

    pub fn view(&self) -> DiffView {
        let mut budget = MAX_INLINE_PAIRS;
        let files = (self.result.files.iter().zip(&self.files))
            .enumerate()
            .map(|(index, (file, parsed))| FileView {
                path: file.path.clone(),
                old_path: file.old_path.clone(),
                status: file.status,
                binary: file.binary || parsed.is_binary(),
                submodule: file.submodule,
                combined: parsed.is_combined() || file.status == Status::Unmerged,
                added: file.added,
                removed: file.removed,
                omitted: file.omitted.then(|| {
                    let size = fr_core::files::human_size(self.ask.max_bytes.unwrap_or(16 << 20));
                    fr_core::tf!("改动超过 {size}，无法显示。", size)
                }),
                editable: self.editable(index),
                meta: (parsed.header.iter())
                    .filter(|line| SHOWN_HEADERS.iter().any(|shown| line.starts_with(shown)))
                    .map(|line| String::from_utf8_lossy(line).into_owned())
                    .collect(),
                hunks: (parsed.hunks.iter())
                    .map(|hunk| hunk_view(hunk, &mut budget))
                    .collect(),
            })
            .collect();
        DiffView {
            files,
            truncated: self.result.truncated,
        }
    }

    /// 这个文件能不能按块、按行操作：只比了它一个，不是二进制、冲突、类型改了的，也没忽略空白。
    fn editable(&self, index: usize) -> bool {
        let (Some(file), Some(parsed)) = (self.result.files.get(index), self.files.get(index))
        else {
            return false;
        };
        self.result.files.len() == 1
            && !self.ask.ignore_ws
            && !parsed.hunks.is_empty()
            && !parsed.is_binary()
            && !parsed.is_combined()
            && !file.submodule
            && !matches!(file.status, Status::TypeChanged | Status::Unmerged)
    }

    /// 暂存、取消暂存、丢弃整块（`hunk`）或选中的行（`lines`：块下标、块里第几行）。选中的只有上下文
    /// 行、这份改动不能按行操作是错误。
    pub fn apply(
        &self,
        action: ApplyAction,
        hunk: Option<usize>,
        lines: &[(usize, usize)],
    ) -> Result<ApplyPlan> {
        if !self.editable(0) {
            bail!(tr("此文件只能整个操作"));
        }
        let (file, parsed) = (&self.result.files[0], &self.files[0]);
        let reverse = match action {
            ApplyAction::Stage => false,
            ApplyAction::Unstage | ApplyAction::Discard => true,
        };
        let picked: HashSet<(usize, usize)> = lines.iter().copied().collect();
        let chosen = |h: usize, l: usize| match hunk {
            Some(only) => h == only,
            None => picked.contains(&(h, l)),
        };
        if parsed.partial(reverse, chosen).is_none() {
            bail!(tr("未选中改动的行"));
        }
        let count = (parsed.hunks.iter().enumerate())
            .flat_map(|(h, hunk)| {
                hunk.lines
                    .iter()
                    .enumerate()
                    .map(move |(l, line)| (h, l, line))
            })
            .filter(|(h, l, line)| line.kind != LineKind::Context && chosen(*h, *l))
            .count();
        let apply = write::Apply {
            action,
            from: self.ask.from.clone(),
            to: self.ask.to.clone(),
            paths: self.ask.paths.clone(),
            context: self.ask.context,
            rev: self.result.rev.clone(),
            hunk,
            lines: match hunk {
                Some(_) => Vec::new(),
                None => lines.to_vec(),
            },
        };
        let ask = WriteAsk::new(self.ask.repo.clone(), Write::Apply(apply));
        let (method, params) = ask.request()?;
        let (confirm, done) = match action {
            ApplyAction::Discard => (
                Some([
                    tr("丢弃改动？").to_string(),
                    fr_core::tf!(
                        "将从工作区丢弃 {path} 的 {count} 行改动。可在通知中撤销。",
                        path = file.path,
                        count
                    ),
                ]),
                fr_core::tf!("已丢弃 {path} 中的 {count} 行改动", path = file.path, count),
            ),
            _ => (None, String::new()),
        };
        Ok(ApplyPlan {
            call: Call { method, params },
            count,
            confirm,
            done,
        })
    }
}

fn hunk_view(hunk: &patch::Hunk, budget: &mut usize) -> HunkView {
    let texts: Vec<String> = (hunk.lines.iter())
        .map(|line| {
            let text = String::from_utf8_lossy(&line.content);
            let text = text.trim_end_matches('\r');
            match text.char_indices().nth(MAX_CHARS) {
                Some((cut, _)) => format!("{}…", &text[..cut]),
                None => text.to_string(),
            }
        })
        .collect();
    let mut marks: Vec<Vec<Range<usize>>> = vec![Vec::new(); texts.len()];
    let mut at = 0;
    while at < hunk.lines.len() {
        if hunk.lines[at].kind != LineKind::Removed {
            at += 1;
            continue;
        }
        let run = |from: usize, kind: LineKind| {
            (hunk.lines[from..].iter())
                .take_while(|line| line.kind == kind)
                .count()
        };
        let removed = run(at, LineKind::Removed);
        let added = run(at + removed, LineKind::Added);
        for k in 0..removed.min(added) {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            let (old, new) = (at + k, at + removed + k);
            let (old_marks, new_marks) = pair(&texts[old], &texts[new]);
            marks[old] = old_marks;
            marks[new] = new_marks;
        }
        at += removed + added;
    }
    let lines = (hunk.lines.iter().zip(texts).zip(marks))
        .map(|((line, text), marks)| LineView {
            k: match line.kind {
                LineKind::Context => ' ',
                LineKind::Added => '+',
                LineKind::Removed => '-',
            },
            o: line.old_no,
            n: line.new_no,
            m: marks.iter().map(|mark| utf16_range(&text, mark)).collect(),
            t: text,
            nonl: line.no_newline.is_some(),
        })
        .collect();
    HunkView {
        range: format!(
            "@@ -{},{} +{},{} @@",
            hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
        ),
        section: hunk.section.clone(),
        changed: (hunk.lines.iter())
            .filter(|line| line.kind != LineKind::Context)
            .count(),
        lines,
    }
}

/// 字节范围换成 UTF-16 的位置。
fn utf16_range(text: &str, range: &Range<usize>) -> [u32; 2] {
    let at = |byte: usize| text[..byte].encode_utf16().count() as u32;
    [at(range.start), at(range.end)]
}

type Marks = Vec<Range<usize>>;

/// 比较配对的两行，返回旧的一行、新的一行里各自改了的范围。不值得标的时候两边都是空的。
fn pair(old: &str, new: &str) -> (Marks, Marks) {
    if old == new || old.len() > MAX_LINE || new.len() > MAX_LINE {
        return (Marks::new(), Marks::new());
    }
    let (old_tokens, new_tokens) = (tokens(old), tokens(new));
    let old_words: Vec<&str> = old_tokens.iter().map(|range| &old[range.clone()]).collect();
    let new_words: Vec<&str> = new_tokens.iter().map(|range| &new[range.clone()]).collect();
    let ops = capture_diff_slices(Algorithm::Myers, &old_words, &new_words);

    let (mut old_marks, mut new_marks) = (Marks::new(), Marks::new());
    let mut same = 0usize;
    let span = |tokens: &[Range<usize>], index: usize, len: usize| -> Option<Range<usize>> {
        (len > 0).then(|| tokens[index].start..tokens[index + len - 1].end)
    };
    for op in ops {
        match op {
            DiffOp::Equal { old_index, len, .. } => {
                same += old_words[old_index..old_index + len]
                    .iter()
                    .filter(|word| !word.trim().is_empty())
                    .map(|word| word.chars().count())
                    .sum::<usize>();
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => old_marks.extend(span(&old_tokens, old_index, old_len)),
            DiffOp::Insert {
                new_index, new_len, ..
            } => new_marks.extend(span(&new_tokens, new_index, new_len)),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                old_marks.extend(span(&old_tokens, old_index, old_len));
                new_marks.extend(span(&new_tokens, new_index, new_len));
            }
        }
    }
    // 按字数算，不按字节：汉字一个占三个字节，按字节算会显得差别特别大
    let solid = |text: &str| text.chars().filter(|c| !c.is_whitespace()).count();
    let longest = solid(old).max(solid(new));
    if longest == 0 || (same as f32) < longest as f32 * MIN_SIMILARITY {
        return (Marks::new(), Marks::new());
    }
    (join(old, old_marks), join(new, new_marks))
}

/// 拆成词：一串字母数字下划线算一个词，一串空白算一个，别的字符（标点、汉字）一个字符一个。
fn tokens(text: &str) -> Vec<Range<usize>> {
    #[derive(PartialEq, Clone, Copy)]
    enum Kind {
        Word,
        Space,
        Other,
    }
    let kind_of = |c: char| {
        if c.is_ascii_alphanumeric() || c == '_' {
            Kind::Word
        } else if c.is_whitespace() {
            Kind::Space
        } else {
            Kind::Other
        }
    };
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut last: Option<Kind> = None;
    for (at, c) in text.char_indices() {
        let kind = kind_of(c);
        let end = at + c.len_utf8();
        match (last, out.last_mut()) {
            (Some(prev), Some(range)) if prev == kind && kind != Kind::Other => range.end = end,
            _ => out.push(at..end),
        }
        last = Some(kind);
    }
    out
}

/// 去掉只含空白的标记（缩进变了不值得着重标），再把挨着的、中间只隔着空白的标记连成一段。
fn join(text: &str, marks: Marks) -> Marks {
    let mut out: Marks = Vec::new();
    for mark in marks {
        // 两头的空白不算在标记里
        let part = &text[mark.clone()];
        let inner = part.trim();
        if inner.is_empty() {
            continue;
        }
        let start = mark.start + (part.len() - part.trim_start().len());
        let mark = start..start + inner.len();
        match out.last_mut() {
            Some(prev) if text[prev.end..mark.start].trim().is_empty() => prev.end = mark.end,
            _ => out.push(mark),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::repo::End;

    const PATCH: &[u8] = b"diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,3 +1,4 @@ fn main\n one\n-    let count = items.len();\n+    let total = items.len() + 1;\n+// \xe8\xaf\xbb\xe5\x8f\x96\n three\n@@ -9 +10 @@\n-old\r\n+new\r\n\\ No newline at end of file\n";

    fn state(patch: &[u8], ask: DiffAsk) -> DiffState {
        let result = DiffResult {
            files: fr_core::diff::index(patch),
            rev: "r1".into(),
            truncated: false,
        };
        DiffState::new(ask, result, patch)
    }

    fn ask() -> DiffAsk {
        let mut ask = DiffAsk::new("/r", End::Worktree);
        ask.paths = vec!["src/a.rs".into()];
        ask
    }

    #[test]
    fn 补丁拆成行() {
        let view = state(PATCH, ask()).view();
        let file = &view.files[0];
        assert!(file.editable && !file.binary);
        assert_eq!((file.added, file.removed), (3, 2));
        let first = &file.hunks[0];
        assert_eq!(first.range, "@@ -1,3 +1,4 @@");
        assert_eq!((first.section.as_str(), first.changed), ("fn main", 3));
        let kinds: String = first.lines.iter().map(|line| line.k).collect();
        assert_eq!(kinds, " -++ ");
        assert_eq!((first.lines[1].o, first.lines[1].n), (Some(2), None));
        assert_eq!((first.lines[2].o, first.lines[2].n), (None, Some(2)));
        // 行内差异：按 UTF-16 的位置
        let old = &first.lines[1];
        assert_eq!(old.m, [[8, 13]]);
        assert_eq!(&old.t[8..13], "count");
        assert_eq!(first.lines[2].m.len(), 2);
        // 行尾的 \r 去掉；没有末尾换行的标出来
        let second = &file.hunks[1];
        assert_eq!(second.lines[0].t, "old");
        assert!(second.lines[1].nonl && !second.lines[0].nonl);
    }

    #[test]
    fn 汉字的位置按浏览器的下标() {
        let (old, new) = ("// 读取配置文件", "// 读取设置文件");
        let (a, _) = pair(old, new);
        assert_eq!(utf16_range(old, &a[0]), [5, 6]);
        // 四个字节的字符占两个位置
        assert_eq!(utf16_range("😀a", &(4..5)), [2, 3]);
    }

    #[test]
    fn 按块按行暂存() {
        let diff = state(PATCH, ask());
        let whole = diff.apply(ApplyAction::Stage, Some(1), &[]).unwrap();
        assert_eq!(whole.call.method, "repo.index.apply");
        assert_eq!(whole.count, 2);
        assert_eq!(whole.call.params["hunk"], 1);
        assert_eq!(whole.call.params["rev"], "r1");
        assert_eq!(whole.call.params["paths"][0], "src/a.rs");
        assert!(whole.confirm.is_none());
        let some = diff
            .apply(ApplyAction::Stage, None, &[(0, 2), (0, 0)])
            .unwrap();
        assert_eq!(some.count, 1);
        assert_eq!(
            some.call.params["lines"],
            serde_json::json!([[0, 2], [0, 0]])
        );
        // 只选了上下文行：没有要做的
        assert!(diff.apply(ApplyAction::Stage, None, &[(0, 0)]).is_err());
        // 丢弃要先问
        let discard = diff.apply(ApplyAction::Discard, Some(0), &[]).unwrap();
        assert_eq!(discard.call.params["action"], "discard");
        assert!(discard.confirm.is_some() && !discard.done.is_empty());
    }

    #[test]
    fn 只能整个操作的() {
        let binary = b"diff --git a/x.png b/x.png\nindex 1..2 100644\nBinary files a/x.png and b/x.png differ\n";
        let diff = state(binary, ask());
        let view = diff.view();
        assert!(view.files[0].binary && !view.files[0].editable);
        assert_eq!(
            view.files[0].meta,
            ["Binary files a/x.png and b/x.png differ"]
        );
        assert!(diff.apply(ApplyAction::Stage, Some(0), &[]).is_err());
        // 忽略空白的补丁只能看
        let mut loose = ask();
        loose.ignore_ws = true;
        assert!(!state(PATCH, loose).view().files[0].editable);
    }

    #[test]
    fn 行内差异照电脑版() {
        let marked = |text: &str, marks: &Marks| -> Vec<String> {
            marks
                .iter()
                .map(|range| text[range.clone()].to_string())
                .collect()
        };
        let (old, new) = ("return a + b;", "return left * right;");
        let (a, b) = pair(old, new);
        assert_eq!(marked(old, &a), ["a + b"]);
        assert_eq!(marked(new, &b), ["left * right"]);
        assert_eq!(pair("  x = 1", "      x = 1"), (vec![], vec![]));
        assert_eq!(
            pair("fn alpha() {}", "struct Totally { different: u32 }"),
            (vec![], vec![])
        );
    }
}
