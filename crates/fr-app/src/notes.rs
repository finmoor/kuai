//! 本地修改里写的批注（`docs/design/six-features/` 第 1 条）：逐行（也可以一段）写给 AI 的修改意见，
//! 攒好以后整理成一条消息（[`message`]）填进会话的输入框，看过再发；交出去以后清掉。
//!
//! 按主机、仓库存在设置文件旁边（`settings.notes.json`，FR_SETTINGS 指到哪就在哪），关掉 Kuai 不丢。
//! 行号是写批注时工作区里的；写在删除的行上的是修改前的行号（[`Note::removed`]）。

use std::collections::BTreeMap;
use std::path::PathBuf;

use fr_core::i18n::tr;
use fr_core::tf;
use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

use crate::settings::RepoEntry;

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

/// 盘上的样子：键见 [`key`]。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Book {
    #[serde(default)]
    repos: BTreeMap<String, Vec<Note>>,
}

/// 全部批注，第一次用时从盘上读。
#[derive(Default)]
struct Notes {
    book: Option<Book>,
}

impl Global for Notes {}

/// 主机加仓库路径。
fn key(entry: &RepoEntry) -> String {
    format!(
        "{}\n{}",
        entry.server.as_deref().unwrap_or_default(),
        entry.path
    )
}

/// 设置文件旁边的那个文件（同 `term_memory`）。
fn file() -> PathBuf {
    let settings = crate::settings::file();
    let stem = settings
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "settings".to_string());
    settings.with_file_name(format!("{stem}.notes.json"))
}

fn book(cx: &mut App) -> &mut Book {
    let notes = cx.default_global::<Notes>();
    notes.book.get_or_insert_with(|| {
        std::fs::read(file())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    })
}

/// 写进去（先写临时文件再改名）。失败只记日志。
fn save(book: &Book) {
    let path = file();
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    let written = serde_json::to_vec_pretty(book)
        .map_err(std::io::Error::other)
        .and_then(|bytes| std::fs::write(&tmp, bytes))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(err) = written {
        let _ = std::fs::remove_file(&tmp);
        log::warn!("无法保存批注：{err}");
    }
}

/// 这个仓库的批注，按文件、行号排。
pub fn of(entry: &RepoEntry, cx: &mut App) -> Vec<Note> {
    let mut notes = book(cx).repos.get(&key(entry)).cloned().unwrap_or_default();
    notes.sort_by(|a, b| (&a.path, a.removed, a.line).cmp(&(&b.path, b.removed, b.line)));
    notes
}

/// 改这个仓库的批注，改完存盘。
fn edit(entry: &RepoEntry, cx: &mut App, change: impl FnOnce(&mut Vec<Note>)) {
    let book = book(cx);
    let key = key(entry);
    let notes = book.repos.entry(key.clone()).or_default();
    change(notes);
    if notes.is_empty() {
        book.repos.remove(&key);
    }
    save(book);
    cx.refresh_windows();
}

/// 加一条（`id` 由这里定）；同一处已经有了就换掉它的字。
pub fn add(entry: &RepoEntry, mut note: Note, cx: &mut App) {
    edit(entry, cx, |notes| {
        let same = |old: &&mut Note| {
            old.path == note.path
                && old.line == note.line
                && old.end == note.end
                && old.removed == note.removed
        };
        if let Some(old) = notes.iter_mut().find(same) {
            old.text = note.text;
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        let last = notes.iter().map(|old| old.id).max().unwrap_or(0);
        note.id = now.max(last + 1);
        notes.push(note);
    });
}

/// 改一条的字；改成空的就删掉。
pub fn update(entry: &RepoEntry, id: u64, text: String, cx: &mut App) {
    edit(entry, cx, |notes| match text.trim().is_empty() {
        true => notes.retain(|note| note.id != id),
        false => {
            if let Some(note) = notes.iter_mut().find(|note| note.id == id) {
                note.text = text;
            }
        }
    });
}

/// 删掉这几条。
pub fn remove(entry: &RepoEntry, ids: &[u64], cx: &mut App) {
    edit(entry, cx, |notes| {
        notes.retain(|note| !ids.contains(&note.id))
    });
}

/// 整理成一条消息：说明一句，下面编号列出位置和批注。
pub fn message(notes: &[Note]) -> String {
    let mut out = tr("请按下面的批注修改（行号对应当前工作区）：").to_string();
    out.push_str("\n\n");
    for (n, note) in notes.iter().enumerate() {
        out.push_str(&format!("{}. {}\n", n + 1, note.place()));
        for line in note.text.trim().lines() {
            out.push_str("   ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim_end().to_string()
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
    }
}
