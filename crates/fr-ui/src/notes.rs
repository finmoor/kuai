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
    /// 盘上的读不出来（不是没有）：不往回写，免得只剩新写的几条把原来的整本盖掉
    frozen: bool,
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

fn notes(cx: &mut App) -> &mut Notes {
    let notes = cx.default_global::<Notes>();
    if notes.book.is_none() {
        let (book, frozen) = load(&file());
        notes.book = Some(book);
        notes.frozen = frozen;
    }
    notes
}

/// 从盘上读，返回（批注，往后不往回写）。没有这个文件是空的；读不出来的不写，界面上说一声；
/// 内容坏了的原文件改名留着，从空的开始。原来读不出来、坏了都当成空的，写第一条批注就把整本盖掉。
fn load(path: &std::path::Path) -> (Book, bool) {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return (Book::default(), false),
        Err(err) => {
            crate::app_state::report_problem(tf!(
                "无法读取批注：{err}。本次批注改动不会保存。",
                err
            ));
            return (Book::default(), true);
        }
    };
    if let Ok(book) = serde_json::from_slice(&bytes) {
        return (book, false);
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let bad = path.with_extension(format!("json.bad-{stamp}"));
    match std::fs::rename(path, &bad) {
        Ok(()) => {
            crate::app_state::report_problem(tf!(
                "批注文件已损坏，已另存为 {path}",
                path = bad.display()
            ));
            (Book::default(), false)
        }
        Err(err) => {
            crate::app_state::report_problem(tf!(
                "无法读取批注：{err}。本次批注改动不会保存。",
                err
            ));
            (Book::default(), true)
        }
    }
}

/// 写进去（先写临时文件再改名）。写不了的在界面上说一声。
fn save(book: &Book) {
    let path = file();
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    let written = serde_json::to_vec_pretty(book)
        .map_err(std::io::Error::other)
        .and_then(|bytes| std::fs::write(&tmp, bytes))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(err) = written {
        let _ = std::fs::remove_file(&tmp);
        crate::app_state::report_problem(tf!("批注未能保存：{err}", err));
    }
}

/// 这个仓库的批注，按文件、行号排。
pub fn of(entry: &RepoEntry, cx: &mut App) -> Vec<Note> {
    let book = notes(cx).book.get_or_insert_default();
    let mut notes = book.repos.get(&key(entry)).cloned().unwrap_or_default();
    notes.sort_by(|a, b| (&a.path, a.removed, a.line).cmp(&(&b.path, b.removed, b.line)));
    notes
}

/// 改这个仓库的批注，改完存盘。
fn edit(entry: &RepoEntry, cx: &mut App, change: impl FnOnce(&mut Vec<Note>)) {
    let all = notes(cx);
    let frozen = all.frozen;
    let book = all.book.get_or_insert_default();
    let key = key(entry);
    let notes = book.repos.entry(key.clone()).or_default();
    change(notes);
    if notes.is_empty() {
        book.repos.remove(&key);
    }
    if !frozen {
        save(book);
    }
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
            old.anchor = note.anchor;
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
    fn 读不出来的不往回写_坏了的另存() {
        let dir = std::env::temp_dir().join(format!("kuai-notes-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 没有：空的，照常写
        let (book, frozen) = load(&dir.join("none.notes.json"));
        assert!(book.repos.is_empty() && !frozen);
        // 读不出来（这里是个文件夹）：不往回写
        let unreadable = dir.join("dir.notes.json");
        std::fs::create_dir_all(&unreadable).unwrap();
        assert!(load(&unreadable).1);
        // 内容坏了：原文件改名留着，从空的开始
        let broken = dir.join("broken.notes.json");
        std::fs::write(&broken, b"{not json").unwrap();
        let (book, frozen) = load(&broken);
        assert!(book.repos.is_empty() && !frozen);
        assert!(!broken.exists());
        let kept = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("broken.notes.json.bad-")
            })
            .count();
        assert_eq!(kept, 1);
        let _ = std::fs::remove_dir_all(&dir);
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
}
