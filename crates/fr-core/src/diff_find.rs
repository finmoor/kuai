//! 在改动中搜索（电脑版、网页共用）：一行里找出匹配，搜索条上写找到几处。

use std::ops::Range;

use crate::i18n::tr;
use crate::tf;

/// 最多记这么多处匹配：再多也看不过来，省得一个字母搜出几十万处。
pub const MAX_HITS: usize = 5000;

/// 一行里的匹配（字节范围，不重叠），最多 `limit` 个。不区分大小写时两边都按小写比。
pub fn occurrences(hay: &str, needle: &str, case: bool, limit: usize) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if needle.is_empty() || hay.len() < needle.len() {
        return out;
    }
    if case {
        out.extend(
            hay.match_indices(needle)
                .map(|(at, found)| at..at + found.len())
                .take(limit),
        );
        return out;
    }
    let (lower_hay, lower_needle) = (hay.to_lowercase(), needle.to_lowercase());
    if lower_hay.len() == hay.len() {
        // 转小写以后长度没变（绝大多数文字都是），位置直接对得上
        out.extend(
            lower_hay
                .match_indices(&lower_needle)
                .filter(|(at, found)| {
                    hay.is_char_boundary(*at) && hay.is_char_boundary(at + found.len())
                })
                .map(|(at, found)| at..at + found.len())
                .take(limit),
        );
        return out;
    }
    // 少数字母转小写后字节数会变：退一步，只把英文字母不分大小写
    let (hay_bytes, needle_bytes) = (hay.as_bytes(), needle.as_bytes());
    let mut at = 0;
    while at + needle_bytes.len() <= hay_bytes.len() && out.len() < limit {
        let end = at + needle_bytes.len();
        if hay.is_char_boundary(at)
            && hay.is_char_boundary(end)
            && hay_bytes[at..end].eq_ignore_ascii_case(needle_bytes)
        {
            out.push(at..end);
            at = end;
        } else {
            at += 1;
        }
    }
    out
}

/// 搜索条上写的：没找到、几处、超过上限、停在第几处（`pos`）。没输入字时是空的。
pub fn count_text(hits: usize, pos: Option<usize>, typed: bool) -> String {
    match (hits, pos) {
        (0, _) if typed => tr("没有匹配的内容").to_string(),
        (0, _) => String::new(),
        (n, _) if n >= MAX_HITS => tf!("超过 {n} 处", n),
        (n, Some(pos)) => format!("{} / {n}", pos + 1),
        (n, None) => tf!("{n} 处", n),
    }
}

/// 忽略空白时改动上面写的那句话：少显示了几行增加、删除（`added`、`removed`，不忽略时的减去忽略时的）。
pub fn ws_note(added: usize, removed: usize) -> String {
    match added + removed {
        0 => tr("没有仅空白不同的改动").to_string(),
        _ => tf!("已忽略纯空白改动（+{added} −{removed}）", added, removed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(hay: &str, needle: &str, case: bool) -> Vec<Range<usize>> {
        occurrences(hay, needle, case, usize::MAX)
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn 一行里的匹配够数就不再找() {
        assert_eq!(occurrences("aaaa", "a", true, 2), [0..1, 1..2]);
        assert_eq!(occurrences("A a A a", "a", false, 3), [0..1, 2..3, 4..5]);
        assert_eq!(occurrences("İ old OLD old", "old", false, 1), [3..6]);
        assert!(occurrences("aaaa", "a", true, 0).is_empty());
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn 一行里找出所有匹配() {
        assert_eq!(all("let old = Old::new(old);", "old", true), [4..7, 19..22]);
        assert_eq!(
            all("let old = Old::new(old);", "old", false),
            [4..7, 10..13, 19..22]
        );
        // 中文、和字节数不变的大小写
        assert_eq!(all("忽略空白 Ignore", "空白", false), [6..12]);
        assert_eq!(all("ÀB àb", "àb", false), [0..3, 4..7]);
        // 不重叠
        assert_eq!(all("aaaa", "aa", true), [0..2, 2..4]);
        assert!(all("abc", "", true).is_empty());
        assert!(all("ab", "abc", false).is_empty());
        // 转小写后字节数会变的字（İ）在这一行里：英文照样不分大小写，位置不乱
        assert_eq!(all("İstanbul OLD old", "old", false), [10..13, 14..17]);
    }

    #[test]
    fn 忽略空白少显示了几行() {
        assert_eq!(ws_note(0, 0), "没有仅空白不同的改动");
        assert_eq!(ws_note(2, 1), "已忽略纯空白改动（+2 −1）");
    }

    #[test]
    fn 搜索条上写的() {
        assert_eq!(count_text(0, None, false), "");
        assert_eq!(count_text(0, None, true), "没有匹配的内容");
        assert_eq!(count_text(3, None, true), "3 处");
        assert_eq!(count_text(3, Some(1), true), "2 / 3");
        assert_eq!(count_text(MAX_HITS, Some(1), true), "超过 5000 处");
    }
}
