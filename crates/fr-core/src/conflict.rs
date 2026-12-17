//! 合并编辑器（电脑版 fr-git 的 `repo/merge.rs`、网页）共用的：认冲突标记，把文件拆成几处冲突，编辑结果时
//! 每一处的位置跟着挪。位置用什么单位（字节、UTF-16）由调用方定，这里只做加减。

use std::ops::Range;

use serde::Serialize;

/// 一处冲突：在内容里占哪几行（从 0 起，不含末尾），各边是哪几行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Block {
    /// 含冲突标记
    pub lines: Range<usize>,
    pub ours: Range<usize>,
    /// 标记里带着共同祖先（`merge.conflictStyle` 是 diff3、zdiff3）时
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<Range<usize>>,
    pub theirs: Range<usize>,
    pub ours_label: String,
    pub theirs_label: String,
}

/// 一行去掉换行符。
fn body(line: &str) -> &str {
    line.trim_end_matches(['\n', '\r'])
}

/// 这一行是不是以 `mark`（七个同样的字）开头、后面是空格或者行尾；是的话给出后面的名字。
fn marker<'a>(line: &'a str, mark: &str) -> Option<&'a str> {
    let rest = body(line).strip_prefix(mark)?;
    match rest {
        "" => Some(""),
        _ => rest.strip_prefix(' ').map(str::trim),
    }
}

/// 按冲突标记把内容拆成几处（行按 `split_inclusive('\n')` 数）。标记不完整（只有开头没有结尾、
/// 少了 `=======`、套在另一处里面）时 None。
pub fn parse(text: &str) -> Option<Vec<Block>> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut blocks = Vec::new();
    let mut ix = 0;
    while ix < lines.len() {
        let Some(ours_label) = marker(lines[ix], "<<<<<<<") else {
            // 在一处外面出现了中间、结尾的标记：不完整
            if body(lines[ix]) == "=======" || marker(lines[ix], ">>>>>>>").is_some() {
                return None;
            }
            ix += 1;
            continue;
        };
        let start = ix;
        let (mut base_at, mut sep_at, mut end_at) = (None, None, None);
        let mut theirs_label = "";
        for (at, line) in lines.iter().enumerate().skip(start + 1) {
            if marker(line, "<<<<<<<").is_some() {
                return None;
            }
            if sep_at.is_none() && base_at.is_none() && marker(line, "|||||||").is_some() {
                base_at = Some(at);
            } else if sep_at.is_none() && body(line) == "=======" {
                sep_at = Some(at);
            } else if let Some(label) = marker(line, ">>>>>>>") {
                end_at = Some(at);
                theirs_label = label;
                break;
            }
        }
        let (sep, end) = (sep_at?, end_at?);
        let ours_end = base_at.unwrap_or(sep);
        blocks.push(Block {
            lines: start..end + 1,
            ours: start + 1..ours_end,
            base: base_at.map(|base| base + 1..sep),
            theirs: sep + 1..end,
            ours_label: ours_label.to_string(),
            theirs_label: theirs_label.to_string(),
        });
        ix = end + 1;
    }
    Some(blocks)
}

/// 一段文字里有没有冲突标记（行首的 `<<<<<<<`、`=======`、`>>>>>>>`）。
pub fn has_marker(text: &str) -> bool {
    text.lines()
        .any(|line| line.starts_with("<<<<<<<") || line.starts_with(">>>>>>>") || line == "=======")
}

/// 结果里改了一段（`start..old_end` 换成了长 `new_end - start` 的新内容）：每一处的位置跟着挪。
/// 在某一处前面改的整个往后挪，在后面改的不动；两头碰上的不算在里面（在一处的开头、结尾打字不会
/// 并进去），和它有交集的连新内容一起算它的。返回有交集的那几处（被手动改过）。
pub fn transform(
    regions: &mut [Range<usize>],
    start: usize,
    old_end: usize,
    new_end: usize,
) -> Vec<usize> {
    let delta = new_end as isize - old_end as isize;
    let shift = |at: usize| (at as isize + delta).max(0) as usize;
    let mut touched = Vec::new();
    for (ix, region) in regions.iter_mut().enumerate() {
        let (a, b) = (region.start, region.end);
        if old_end <= a {
            *region = shift(a)..shift(b);
        } else if start >= b {
            // 在后面，不动
        } else {
            let a2 = a.min(start);
            let b2 = if old_end > b { new_end } else { shift(b) };
            *region = a2..b2.max(a2);
            touched.push(ix);
        }
    }
    touched
}

/// 按钮把第 `ix` 处整个换成了长 `len` 的内容：它变成新的那一段，后面的几处跟着挪。
pub fn replace_region(regions: &mut [Range<usize>], ix: usize, len: usize) {
    let old = regions[ix].clone();
    let delta = len as isize - old.len() as isize;
    for (other, region) in regions.iter_mut().enumerate() {
        if other == ix {
            *region = old.start..old.start + len;
        } else if region.start >= old.end && !(region.start == old.start && other < ix) {
            let shift = |at: usize| (at as isize + delta).max(0) as usize;
            *region = shift(region.start)..shift(region.end);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "head
<<<<<<< HEAD
ours 1
ours 2
=======
theirs 1
>>>>>>> feature
middle
<<<<<<< HEAD
=======
only theirs
>>>>>>> feature
tail
";

    #[test]
    fn 拆成几处_位置对得上() {
        let blocks = parse(TEXT).unwrap();
        assert_eq!(blocks.len(), 2);
        let lines: Vec<&str> = TEXT.split_inclusive('\n').collect();
        let block = &blocks[0];
        assert_eq!(block.lines, 1..7);
        assert_eq!(lines[block.ours.clone()].concat(), "ours 1\nours 2\n");
        assert_eq!(lines[block.theirs.clone()].concat(), "theirs 1\n");
        assert_eq!(block.ours_label, "HEAD");
        assert_eq!(block.theirs_label, "feature");
        assert_eq!(block.base, None);
        assert!(blocks[1].ours.is_empty());
        assert_eq!(blocks[1].lines, 8..12);
    }

    #[test]
    fn 带共同祖先_crlf_最后一行没换行也认得() {
        let text = "a\r\n<<<<<<< HEAD\r\nours\r\n||||||| base\r\norig\r\n=======\r\ntheirs\r\n>>>>>>> x\r\nz";
        let blocks = parse(text).unwrap();
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        assert_eq!(lines[blocks[0].base.clone().unwrap()].concat(), "orig\r\n");
        assert_eq!(lines[blocks[0].ours.clone()].concat(), "ours\r\n");
        assert_eq!(blocks[0].theirs_label, "x");
        // 没有冲突的：空的
        assert_eq!(parse("plain\n"), Some(Vec::new()));
    }

    #[test]
    fn 标记不完整的不认() {
        assert_eq!(parse("<<<<<<< HEAD\nours\n=======\ntheirs\n"), None);
        assert_eq!(parse("<<<<<<< HEAD\nours\n>>>>>>> x\n"), None);
        assert_eq!(parse("a\n=======\nb\n"), None);
        assert_eq!(
            parse("<<<<<<< A\n<<<<<<< B\n=======\n>>>>>>> B\n=======\n>>>>>>> A\n"),
            None
        );
        // 只是长得像：前面有别的字、后面紧跟着别的字
        assert_eq!(parse("x <<<<<<< a\n<<<<<<<<\n"), Some(Vec::new()));
    }

    #[test]
    fn 编辑时各处的位置跟着挪() {
        // 三处：0..10、20..30、40..40（空的）
        let mut regions = vec![0..10, 20..30, 40..40];
        // 在两处之间插 5 个字：后面两处往后挪，都没碰到
        assert!(transform(&mut regions, 15, 15, 20).is_empty());
        assert_eq!(regions, vec![0..10, 25..35, 45..45]);
        // 在第二处的开头打字：不并进去
        assert!(transform(&mut regions, 25, 25, 26).is_empty());
        assert_eq!(regions, vec![0..10, 26..36, 46..46]);
        // 在第二处的结尾打字：也不并进去
        assert!(transform(&mut regions, 36, 36, 37).is_empty());
        assert_eq!(regions, vec![0..10, 26..36, 47..47]);
        // 在第一处里删掉 4 个字：算手动改过，后面跟着往前挪
        assert_eq!(transform(&mut regions, 2, 6, 2), vec![0]);
        assert_eq!(regions, vec![0..6, 22..32, 43..43]);
        // 从第一处中间删到第二处中间：两处都碰到了
        assert_eq!(transform(&mut regions, 3, 25, 4), vec![0, 1]);
        assert_eq!(regions, vec![0..4, 3..11, 22..22]);
    }

    #[test]
    fn 按钮替换一处() {
        let mut regions = vec![0..10, 20..30, 40..40];
        // 第二处换成 2 个字：后面的往前挪 8
        replace_region(&mut regions, 1, 2);
        assert_eq!(regions, vec![0..10, 20..22, 32..32]);
        // 空的那处换成 5 个字
        replace_region(&mut regions, 2, 5);
        assert_eq!(regions, vec![0..10, 20..22, 32..37]);
        // 第一处换成空的
        replace_region(&mut regions, 0, 0);
        assert_eq!(regions, vec![0..0, 10..12, 22..27]);
    }

    #[test]
    fn 认得冲突标记() {
        assert!(has_marker("a\n<<<<<<< HEAD\nb\n"));
        assert!(has_marker("=======\n"));
        assert!(!has_marker("a ======= b\n"));
        assert!(!has_marker("plain\n"));
    }
}
