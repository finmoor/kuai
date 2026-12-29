//! 终端里弹的框：不问是哪家程序，照样子认。
//!
//! [`list`] 认「指着一项的一列选项、底下写着回车」，对话里出成能点的选项；认不出的照画面显示，[`keys`] 说
//! 给人按的键是哪几个。各家自己的框（批准命令、计划、多选）由插件认，插件说只能到终端操作的才到这里。

use crate::term_text::cells;

/// 一列选项。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listed {
    /// 选项上面写的：问的那一句（没有的是头一行）、其余的
    pub title: String,
    pub detail: String,
    pub options: Vec<Pick>,
    /// 按 Esc 能关掉
    pub esc: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pick {
    pub label: String,
    pub hint: String,
    pub pointed: bool,
    /// 打着勾：现在用着的
    pub current: bool,
}

/// 指着一项的记号
const POINTERS: [char; 9] = ['❯', '›', '▶', '▸', '►', '➤', '➜', '→', '>'];
const OPTIONS: usize = 12;
/// 选项底下最多还有几行字
const FOOT: usize = 4;

/// 整行是框线。
fn ruled(text: &str) -> bool {
    let line = |c: char| ('\u{2500}'..='\u{257f}').contains(&c) || matches!(c, '▔' | '▁');
    !text.is_empty() && text.chars().all(line)
}

/// 一行字：去掉外面的边框；整行是框线的算空行。
fn inner(row: &str) -> String {
    let text = row.trim();
    let edge = |c: char| matches!(c, '│' | '┃' | '║');
    if ruled(text) {
        return String::new();
    }
    let inside = (text.strip_prefix(edge)).and_then(|rest| rest.strip_suffix(edge));
    match inside {
        // 左边的框线换成一格空白：各列还对得齐
        Some(inside) => {
            let lead = row.len() - row.trim_start().len();
            format!("{} {}", &row[..lead], inside.trim_end())
        }
        None => row.trim_end().to_string(),
    }
}

/// 提示里写着这个键（整个词）。
fn says(text: &str, key: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| word == key)
}

fn enters(text: &str) -> bool {
    says(text, "enter")
        || says(text, "return")
        || text.contains(['↵', '⏎'])
        || text.contains("回车")
}

/// 一行选项：指着没有、名字从第几格开始、名字那一截。
fn option(row: &str) -> Option<(bool, usize, &str)> {
    let lead = row.len() - row.trim_start().len();
    let rest = &row[lead..];
    let first = rest.chars().next()?;
    let (pointed, label) = match POINTERS.contains(&first) {
        true => {
            let label = rest[first.len_utf8()..].trim_start();
            (label.len() < rest.len() - first.len_utf8(), label)
        }
        false => (false, rest),
    };
    let label = if pointed { label } else { rest };
    (!label.is_empty()).then(|| (pointed, cells(&row[..row.len() - label.len()]), label))
}

/// `1. Yes`、`1) Yes` 开头的编号。
fn number(label: &str) -> Option<(usize, &str)> {
    let digits = label.bytes().take_while(u8::is_ascii_digit).count();
    let rest = label[digits..]
        .strip_prefix(". ")
        .or_else(|| label[digits..].strip_prefix(") "))?;
    Some((label[..digits].parse().ok()?, rest.trim_start()))
}

/// 有的写法不能照「挪过去、回车」选：要勾的、要打字的、滚出去了几项的。
fn odd(text: &str) -> bool {
    let low = text.to_lowercase();
    // 右边带着预览框的
    [
        "[ ]", "[x]", "[✔]", "[✓]", "☐", "☑", "☒", "⌕", "│", "┌", "╭", "└", "╰",
    ]
    .iter()
    .any(|mark| low.contains(mark))
}

fn scrolled(text: &str) -> bool {
    let text = text.trim();
    let more = text.contains("more") || text.chars().count() <= 2;
    text.starts_with(['↑', '↓', '▲', '▼', '…']) && more && !text.contains(" to ")
}

/// 认 `whole`（一个框，或者整屏）里的一列选项。说不准的是 None：宁可照画面给人按键。
pub fn list(whole: &[&str]) -> Option<Listed> {
    let rows: Vec<String> = whole.iter().map(|row| inner(row)).collect();
    let end = rows.iter().rposition(|row| !row.trim().is_empty())? + 1;
    let shown: Vec<Option<(bool, usize, &str)>> = rows[..end].iter().map(|r| option(r)).collect();
    // 只指着一项
    let mut pointed = (0..end).filter(|&at| shown[at].is_some_and(|(pointed, ..)| pointed));
    let at = pointed.next().filter(|_| pointed.next().is_none())?;
    let (_, column, label) = shown[at]?;
    let numbered = number(label).is_some();
    // 是选项的那一行；缩进得更深的是上一项的说明
    let own = |at: usize| {
        shown[at].is_some_and(|(_, from, label)| {
            from == column && number(label).is_some() == numbered && !scrolled(label)
        })
    };
    let below = |at: usize| shown[at].is_some_and(|(_, from, _)| from > column);
    let blank = |at: usize| rows[at].trim().is_empty();
    let mut first = at;
    while let Some(up) = first.checked_sub(1) {
        let gap = numbered && blank(up) && up > 0 && (own(up - 1) || below(up - 1));
        if !(own(up) || below(up) || gap) {
            break;
        }
        first = up;
    }
    // 标题和选项一样齐、中间没空行时分不清
    while !own(first) {
        first += 1;
    }
    let mut last = at;
    while last + 1 < end {
        let next = last + 1;
        let gap = numbered && blank(next) && next + 1 < end && own(next + 1);
        if !(own(next) || below(next) || gap) {
            break;
        }
        last = next;
    }
    let foot: Vec<&String> = (rows[last + 1..end].iter())
        .filter(|row| !row.trim().is_empty())
        .collect();
    let hint = (foot.iter().map(|row| row.trim()))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let typed = [
        "to search",
        "to filter",
        "type to",
        "to toggle",
        "to adjust",
    ]
    .iter()
    .any(|word| hint.contains(word));
    if foot.is_empty() || foot.len() > FOOT || !enters(&hint) || typed {
        return None;
    }
    if (last + 1 < end && !numbered && !blank(last + 1))
        || (first > 0 && !numbered && !blank(first - 1))
    {
        return None;
    }
    let mut options: Vec<Pick> = Vec::new();
    for at in first..=last {
        let text = rows[at].trim();
        if blank(at) {
            continue;
        }
        if odd(text) || scrolled(text) {
            return None;
        }
        if !own(at) {
            let hint = &mut options.last_mut()?.hint;
            if !hint.is_empty() {
                hint.push(' ');
            }
            hint.push_str(text);
            continue;
        }
        let (pointed, _, label) = shown[at]?;
        let label = match (numbered, number(label)) {
            (true, Some((n, label))) if n == options.len() + 1 => label,
            (true, _) => return None,
            (false, _) => label,
        };
        let (label, hint) = match label.find("  ") {
            Some(at) => (&label[..at], label[at..].trim()),
            None => (label, ""),
        };
        let name = label.trim_end().trim_end_matches(['✔', '✓']).trim_end();
        options.push(Pick {
            label: name.to_string(),
            hint: hint.trim_matches(['✔', '✓', ' ']).to_string(),
            pointed,
            current: name.len() < label.trim_end().len() || hint.contains(['✔', '✓']),
        });
    }
    let twice = |at: usize| {
        options[..at]
            .iter()
            .any(|one| one.label == options[at].label)
    };
    if !(2..=OPTIONS).contains(&options.len())
        || (0..options.len()).any(|at| twice(at) || options[at].label.is_empty())
    {
        return None;
    }
    // 框顶上的线以上是别的
    let top = (whole[..first].iter()).rposition(|row| ruled(row.trim()));
    let mut head = (rows[top.map_or(0, |at| at + 1)..first].iter().rev())
        .map(|row| row.trim())
        .skip_while(|row| row.is_empty())
        .collect::<Vec<_>>();
    head.reverse();
    let mut head: Vec<&str> = head.into_iter().skip_while(|row| row.is_empty()).collect();
    // 问的那一句；没有问句的是头一行
    let asks = (head.iter()).rposition(|row| row.ends_with(['?', '？']));
    let title = match head.is_empty() {
        true => String::new(),
        false => head.remove(asks.unwrap_or(0)).to_string(),
    };
    let detail = head.join("\n").trim().to_string();
    if odd(&title) || odd(&detail) {
        return None;
    }
    Some(Listed {
        title,
        detail,
        options,
        esc: says(&hint, "esc") || says(&hint, "escape"),
    })
}

/// 画面里写着的、给人按的键（写法见 [`crate::keys::parse`]）：方向键、回车、Esc 总有，别的照提示加。
pub fn keys(rows: &[&str]) -> Vec<String> {
    const LETTERS: usize = 6;
    let mut out: Vec<String> = ["up", "down", "left", "right", "enter", "esc"]
        .map(String::from)
        .to_vec();
    let end = (rows.iter()).rposition(|row| !row.trim().is_empty());
    let low: Vec<String> = (rows.iter())
        .take(end.map_or(0, |end| end + 1))
        .map(|row| inner(row).trim().to_lowercase())
        .collect();
    let hints = low[low.len().saturating_sub(6)..].join(" · ");
    for (word, key) in [("tab", "tab"), ("space", "space")] {
        if says(&hints, word) {
            out.push(key.to_string());
        }
    }
    let mut add = |key: String| {
        if !out.contains(&key) {
            out.push(key);
        }
    };
    // `1. Yes`、`1: Bad  2: Fine`
    let mut count = 0;
    for row in &low {
        let row = row.trim_start_matches(|c| POINTERS.contains(&c)).trim();
        for part in row.split("  ").map(str::trim) {
            let mut chars = part.chars();
            let digit = chars.next().filter(char::is_ascii_digit);
            let apart = matches!(chars.next(), Some('.' | ':' | ')'));
            if let Some(digit) = digit.filter(|_| apart && chars.next() == Some(' '))
                && count < OPTIONS
            {
                add(digit.to_string());
                count += 1;
            }
        }
    }
    // `y to confirm`、`[y/n]`
    let mut count = 0;
    for part in hints.split([',', '·', '•', '|', '(', ')', '[', ']']) {
        let part = part.trim();
        let single = |text: &str| text.len() == 1 && text.bytes().all(|b| b.is_ascii_lowercase());
        let first = part.split(" to ").next().filter(|_| part.contains(" to "));
        let named = first.filter(|key| single(key)).into_iter();
        let pair = part.split('/').all(single) && part.contains('/');
        let pair = part.split('/').filter(|_| pair);
        for key in named.chain(pair) {
            if count < LETTERS {
                add(key.to_string());
                count += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(rows: &[&str]) -> Option<Vec<String>> {
        list(rows).map(|found| found.options.into_iter().map(|one| one.label).collect())
    }

    #[test]
    fn 一列选项_编号的_不编号的_带说明的_有边框的() {
        let found = list(&[
            "────────────────────────────",
            "  Keep this change?",
            "  It touches 3 files.",
            "",
            "  ❯ 1. Yes",
            "       Applies it now",
            "",
            "    2. No ✔",
            "",
            "  press enter to continue · esc to go back",
        ])
        .unwrap();
        assert_eq!(
            (found.title.as_str(), found.detail.as_str()),
            ("Keep this change?", "It touches 3 files.")
        );
        assert!(found.esc);
        let shown: Vec<_> = (found.options.iter())
            .map(|one| {
                (
                    one.label.as_str(),
                    one.hint.as_str(),
                    one.pointed,
                    one.current,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("Yes", "Applies it now", true, false),
                ("No", "", false, true)
            ]
        );

        // 提示紧挨着选项；框顶上的线以上不是它的
        let form = [
            "● 前面的话",
            "────────────────",
            "  Which one?",
            "  Dry run",
            "  › 1. True",
            "    2. False",
            "  enter to submit | esc to cancel",
        ];
        let found = list(&form).unwrap();
        assert_eq!(
            (found.title.as_str(), found.options.len()),
            ("Which one?", 2)
        );

        let boxed = [
            "╭──────────────────────╮",
            "│ Pick a branch        │",
            "│                      │",
            "│   main      default  │",
            "│ > feature            │",
            "│                      │",
            "│ ↑/↓ move, enter pick │",
            "╰──────────────────────╯",
        ];
        assert_eq!(labels(&boxed).unwrap(), ["main", "feature"]);
        assert!(!list(&boxed).unwrap().esc);
    }

    #[test]
    fn 说不准的不认() {
        let menu = |options: &[&str], foot: &str| {
            let mut rows = vec!["Pick", ""];
            rows.extend(options);
            rows.extend(["", foot]);
            labels(&rows)
        };
        let enter = "enter to select";
        assert!(menu(&["> One", "  Two"], enter).is_some());
        for (options, foot) in [
            // 没说回车、底下不是提示
            (&["> One", "  Two"][..], "esc to close"),
            // 只有一项、指着两项、没指着
            (&["> One"][..], enter),
            (&["> One", "> Two"][..], enter),
            (&["  One", "  Two"][..], enter),
            // 要勾的、要打字找的、滚出去了几项的
            (&["> [ ] One", "  [x] Two"][..], enter),
            (&["> One", "  Two"][..], "type to search · enter to select"),
            (&["> One", "  Two"][..], "space to toggle · enter to save"),
            (&["> One", "  Two", "  ↓ 3 more"][..], enter),
            (&["> 2. One", "  3. Two"][..], enter),
            // 名字一样的分不清
            (&["> One", "  One"][..], enter),
        ] {
            assert_eq!(menu(options, foot), None, "{options:?} {foot}");
        }
        // 对话底下的输入框
        assert_eq!(
            labels(&["● Press enter to run", "", "> hello", "", "? for shortcuts"]),
            None
        );
    }

    #[test]
    fn 按键照画面底下写的加() {
        let more = |rows: &[&str]| keys(rows).split_off(6);
        assert_eq!(more(&["Pick", "", "enter to select"]), Vec::<String>::new());
        assert_eq!(
            more(&["space to toggle · tab to switch tabs"]),
            ["tab", "space"]
        );
        assert_eq!(more(&["1: Bad    2: Fine   0: Dismiss"]), ["1", "2", "0"]);
        assert_eq!(more(&["Continue? [y/n]"]), ["y", "n"]);
        assert_eq!(more(&["s to skip, enter to go on"]), ["s"]);
    }
}
