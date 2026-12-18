//! 本地修改里写的批注（逐行或一段，写给 AI 的修改意见）：一条批注、整理成发给会话的一条消息、
//! 前面插了删了行以后按内容找回它那一行。电脑版、网页共用；存在哪各自管（电脑版设置文件旁边，网页这个浏览器里）。
//! 行号是写批注时工作区里的；写在删除的行上的是修改前的行号（[`Note::removed`]）。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::tf;

/// 一条批注。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// 在这个仓库里唯一（写下时的毫秒数）
    pub id: u64,
    /// 相对仓库根，`/` 分隔
    pub path: String,
    /// 第几行到第几行（只有一行时一样）
    pub line: u32,
    pub end: u32,
    /// 写在删除的行上：行号是修改前的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
    pub text: String,
    /// 写的时候最后那一行的内容：前面插了、删了行以后靠它重新找到那一行，发给会话时也一起带上
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
}

impl Note {
    /// 消息里写的位置：`src/a.ts:16`、`src/a.ts:8–11`，删除的行注明。
    pub fn place(&self) -> String {
        let range = match self.end > self.line {
            true => format!("{}–{}", self.line, self.end),
            false => self.line.to_string(),
        };
        let at = format!("{}:{range}", self.path);
        match self.removed {
            true => tf!("{at}（删除的行，行号为修改前）", at),
            false => at,
        }
    }

    /// 列表、行尾写的行号：「第 16 行」「第 8–11 行」。
    pub fn lines(&self) -> String {
        match self.end > self.line {
            true => tf!(
                "第 {a}–{b} 行",
                a = self.line.to_string(),
                b = self.end.to_string()
            ),
            false => tf!("第 {n} 行", n = self.line.to_string()),
        }
    }

    /// 这个文件的这一行（新文件的行号，删除的行是修改前的）在不在这条批注里。
    pub fn covers(&self, line: u32, removed: bool) -> bool {
        self.removed == removed && (self.line..=self.end).contains(&line)
    }
}

/// 整理成一条消息：说明一句，下面编号列出位置和批注。
pub fn message(notes: &[Note]) -> String {
    let mut out = tr("请按下面的批注修改（行号对应当前工作区）：").to_string();
    out.push_str("\n\n");
    for (n, note) in notes.iter().enumerate() {
        out.push_str(&format!("{}. {}\n", n + 1, note.place()));
        // 那一行写的时候的内容：行号对不上了也认得出是哪一行
        if let Some(anchor) = note
            .anchor
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
        {
            out.push_str("   > ");
            out.push_str(anchor);
            out.push('\n');
        }
        for line in note.text.trim().lines() {
            out.push_str("   ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim_end().to_string()
}

/// 批注写下时那一行的内容和现在对不上了（前面插了、删了行）：在这份改动里找内容一样的那一行，只有
/// 一处就挪过去（整段一起挪），找不到或者不止一处就当找不到它那一行（不画，免得挂到别的代码上）。
pub fn relocate(note: &mut Note, keys: &[Option<(u32, bool)>], texts: &[Option<String>]) {
    let Some(anchor) = note.anchor.as_deref() else {
        return;
    };
    let anchor = anchor.trim_end();
    let here = (keys.iter().zip(texts))
        .find(|(key, _)| **key == Some((note.end, note.removed)))
        .and_then(|(_, text)| text.as_deref());
    if here == Some(anchor) {
        return;
    }
    let mut same = (keys.iter().zip(texts))
        .filter(|(key, text)| {
            key.is_some_and(|(_, removed)| removed == note.removed)
                && text.as_deref() == Some(anchor)
        })
        .filter_map(|(key, _)| key.map(|(line, _)| line));
    match (same.next(), same.next()) {
        (Some(end), None) => {
            let span = note.end - note.line;
            note.end = end;
            note.line = end.saturating_sub(span);
        }
        // 没有这样的行，或者不止一处：放到一个找不到的行上
        _ => note.end = u32::MAX,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(path: &str, line: u32, end: u32, removed: bool, text: &str) -> Note {
        Note {
            id: 0,
            path: path.into(),
            line,
            end,
            removed,
            text: text.into(),
            anchor: None,
        }
    }

    #[test]
    fn 整理成一条消息() {
        let notes = [
            note("src/a.ts", 16, 16, false, "改成从配置读"),
            note("src/b.ts", 8, 11, false, "过期要报错\n不能按 0 算"),
            note("src/c.ts", 3, 3, true, "这行别删"),
        ];
        assert_eq!(
            message(&notes),
            "请按下面的批注修改（行号对应当前工作区）：\n\n\
             1. src/a.ts:16\n   改成从配置读\n\
             2. src/b.ts:8–11\n   过期要报错\n   不能按 0 算\n\
             3. src/c.ts:3（删除的行，行号为修改前）\n   这行别删"
        );
        assert_eq!(notes[1].lines(), "第 8–11 行");
        assert!(notes[1].covers(9, false));
        assert!(!notes[1].covers(9, true));
        assert!(!notes[1].covers(12, false));
        // 带着那一行的内容
        let mut with = note("src/a.ts", 16, 16, false, "改成从配置读");
        with.anchor = Some("  let port = 8080;".into());
        assert_eq!(
            message(&[with]),
            "请按下面的批注修改（行号对应当前工作区）：\n\n\
             1. src/a.ts:16\n   > let port = 8080;\n   改成从配置读"
        );
    }

    #[test]
    fn 前面插了行以后批注按内容找回它那一行() {
        let keys = [None, Some((1, false)), Some((2, false)), Some((3, false))];
        let texts = [
            None,
            Some("let a = 1;".to_string()),
            Some("let port = 8080;".to_string()),
            Some("let b = 2;".to_string()),
        ];
        let mut one = note("a", 1, 1, false, "");
        one.anchor = Some("let port = 8080;".into());
        // 写的时候在第 1 行，前面插了一行以后到了第 2 行
        relocate(&mut one, &keys, &texts);
        assert_eq!((one.line, one.end), (2, 2));
        // 对得上的不动
        relocate(&mut one, &keys, &texts);
        assert_eq!((one.line, one.end), (2, 2));
        // 那一行没了：不画
        let mut gone = note("a", 3, 3, false, "");
        gone.anchor = Some("删掉的那行".into());
        relocate(&mut gone, &keys, &texts);
        assert_eq!(gone.end, u32::MAX);
        // 一样的内容不止一处：认不准，不画
        let dup = [None, Some("x".to_string()), Some("x".to_string()), None];
        let mut twice = note("a", 3, 3, false, "");
        twice.anchor = Some("x".into());
        relocate(&mut twice, &keys, &dup);
        assert_eq!(twice.end, u32::MAX);
    }
}
