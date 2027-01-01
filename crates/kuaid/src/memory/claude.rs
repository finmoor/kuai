//! Claude Code 用的那一份（`~/.kuai/memory/<编号>/claude/`，`autoMemoryDirectory` 指到这里）和正本对齐。
//!
//! 每条记着上次对齐时两边的样子（[`Base`]）：只有一边变了照变的那边；都变了留正本，它那份另存成一条，标出冲突。
//! 它删掉的是归档，不是删除。像有密钥的留在它那份里，不收。`MEMORY.md` 每次重新生成，它自己多写的行收成一条。
//!
//! 它正写着的时候不动：最近一次写入过了 [`super::QUIET`] 才收；起会话以前、这边刚改过的不等。

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::Result;
use fr_core::memory::{INDEX, Note, Wrong, is_name, secret_line, without_far};
use serde::{Deserialize, Serialize};

use super::{Memory, One, QUIET, files, mended, now, short, write};
use crate::private;
use crate::sync::LockExt as _;

/// 上次对齐时。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Base {
    /// 名称 → 它那份的内容、正本的版本
    notes: BTreeMap<String, (String, String)>,
    /// 生成的 `MEMORY.md`
    index: String,
}

fn hash(text: &str) -> String {
    fr_core::mcp::digest_of(text)
}

impl Memory {
    /// 在 `cwd` 里起 Claude Code 时用哪个目录；没开的是 None，它照旧用自己的。
    pub fn for_claude(&self, cwd: &str) -> Option<PathBuf> {
        let one = self.serves("claude").then(|| self.on(cwd)).flatten()?;
        if let Err(err) = self.align(&one, true) {
            crate::daemon::log(&format!("Memory for {}: {err:#}", one.name));
            return None;
        }
        Some(self.claude_dir(&one))
    }

    pub(super) fn claude_dir(&self, one: &One) -> PathBuf {
        self.dir(one).join("claude")
    }

    /// 看一遍各个项目：它写过东西的收进来。
    pub(super) fn watch(&self) {
        for one in &self.live() {
            match self.align(one, false) {
                Ok(true) => self.changed(),
                Ok(false) => {}
                Err(err) => crate::daemon::log(&format!("Memory for {}: {err:#}", one.name)),
            }
        }
    }

    /// 它写了、像有密钥没收的：文件名、第几行。
    pub(super) fn held(&self, one: &One) -> Vec<(String, usize)> {
        (files(&self.claude_dir(one)).into_iter())
            .filter_map(|(stem, text, _)| Some((format!("{stem}.md"), secret_line(&text)?)))
            .collect()
    }

    /// 对齐一次，回正本变了没有。`hurry`：不等它写完。
    pub(super) fn align(&self, one: &One, hurry: bool) -> Result<bool> {
        let dir = self.claude_dir(one);
        let first = !dir.is_dir();
        if first && !hurry {
            return Ok(false);
        }
        let _work = self.work.locked();
        std::fs::create_dir_all(&dir)?;
        let at = self.dir(one).join("claude.json");
        let base: Base = private::load(&at);
        let theirs = files(&dir);
        let index = std::fs::read_to_string(dir.join(INDEX)).unwrap_or_default();
        let moved = |name: &str, text: &str| {
            (base.notes.get(name)).is_none_or(|(was, _)| *was != hash(text))
        };
        if !hurry {
            let quiet = now().saturating_sub(QUIET.as_secs());
            let index_at = (dir.join(INDEX).metadata())
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |at| at.as_secs());
            let fresh = theirs
                .iter()
                .any(|(name, text, at)| *at > quiet && moved(name, text));
            if fresh || (index != base.index && index_at > quiet) {
                return Ok(false);
            }
        }

        let mut whole = self.whole(one);
        let was = whole.state.clone();
        let mut next = Base::default();
        // 从它那边收进来的、跟着它归档的
        let (mut saved, mut gone) = (Vec::new(), Vec::new());
        let mut seen = BTreeSet::new();
        for (stem, text, at) in theirs {
            let file = dir.join(format!("{stem}.md"));
            let sum = hash(&text);
            let known = base.notes.get(&stem);
            // 没动过的：照正本
            if let Some((_, rev)) = known.filter(|(old, _)| *old == sum) {
                seen.insert(stem.clone());
                let mine = (whole.get(&stem))
                    .filter(|note| !whole.state.archived.contains(&stem) && note.suits(&whole.at));
                match mine {
                    Some(note) if note.rev() == *rev => {
                        next.notes.insert(stem, (sum, rev.clone()));
                    }
                    Some(note) => {
                        let text = self.told_far(note).write();
                        write(&file, &text)?;
                        next.notes.insert(stem, (hash(&text), note.rev()));
                    }
                    None => std::fs::remove_file(&file)?,
                }
                continue;
            }
            // 刚建出来还没写的、像有密钥的：留着
            if text.trim().is_empty() || secret_line(&text).is_some() {
                seen.insert(stem.clone());
                if let Some(known) = known {
                    next.notes.insert(stem, known.clone());
                }
                continue;
            }
            let mut read = Note::read(&stem, &text);
            read.text = without_far(&read.text).to_string();
            let mut note = mended(read, at);
            note.host = self.around.projects.machine().to_string();
            if note.by != "claude" {
                note.by = "claude".into();
                note.at = at;
            }
            if note.wrong().is_some_and(|wrong| wrong != Wrong::Quote) {
                continue;
            }
            // 只用于别的主机的那条占着这个名称：它没看过，换一个
            if whole
                .get(&note.name)
                .is_some_and(|old| !old.suits(&whole.at))
            {
                note.name = whole.free(&note.name);
            }
            seen.insert(note.name.clone());
            let mine = whole.get(&note.name).cloned();
            let clear = match (&mine, known) {
                (None, _) => true,
                // 两边改成了一样的也算
                (Some(mine), known) => {
                    mine.rev() == note.rev() || known.is_some_and(|(_, rev)| mine.rev() == *rev)
                }
            };
            if !clear {
                let mine = mine.unwrap_or_default();
                let name = whole.free(&note.name);
                let spare = Note {
                    name: name.clone(),
                    ..note
                };
                self.write_note(one, &spare)?;
                whole.state.clash.insert(name.clone());
                let text = spare.write();
                write(&dir.join(format!("{name}.md")), &text)?;
                seen.insert(name.clone());
                saved.push(name.clone());
                next.notes.insert(name, (hash(&text), spare.rev()));
                whole.notes.push(spare);
                // 它起的文件名不合规矩的，换成正本的
                if mine.name != stem {
                    std::fs::remove_file(&file)?;
                }
                if !whole.state.archived.contains(&mine.name) {
                    let text = self.told_far(&mine).write();
                    write(&dir.join(format!("{}.md", mine.name)), &text)?;
                    let known = (hash(&text), mine.rev());
                    next.notes.insert(mine.name.clone(), known);
                } else if mine.name == stem {
                    std::fs::remove_file(&file)?;
                }
                continue;
            }
            // 换过名字的：文件跟着改
            let kept = match note.name == stem {
                true => sum,
                false => {
                    let text = note.write();
                    write(&dir.join(format!("{}.md", note.name)), &text)?;
                    std::fs::remove_file(&file)?;
                    hash(&text)
                }
            };
            self.write_note(one, &note)?;
            whole.state.archived.remove(&note.name);
            next.notes.insert(note.name.clone(), (kept, note.rev()));
            whole.notes.retain(|old| old.name != note.name);
            saved.push(note.name.clone());
            whole.notes.push(note);
        }
        // 它删掉的归档；这边改过的放回去
        for (name, (_, rev)) in &base.notes {
            if !seen.contains(name)
                && !whole.state.archived.contains(name)
                && whole.get(name).is_some_and(|note| note.rev() == *rev)
            {
                whole.state.pinned.remove(name);
                whole.state.archived.insert(name.clone());
                gone.push(name.clone());
            }
        }
        for line in self.lines_of(&index, &base.index) {
            let mut note = mended(Note::read("", &line), now());
            note.host = self.around.projects.machine().to_string();
            note.name = whole.free(&note.name);
            note.about = short(&line, fr_core::memory::ABOUT_MOST);
            if is_name(&note.name) && note.wrong().is_none() {
                self.write_note(one, &note)?;
                saved.push(note.name.clone());
                whole.notes.push(note);
            }
        }
        // 正本里有、它那里没有的
        for note in whole.live() {
            if !next.notes.contains_key(&note.name) && !seen.contains(&note.name) {
                let text = self.told_far(&note).write();
                write(&dir.join(format!("{}.md", note.name)), &text)?;
                next.notes
                    .insert(note.name.clone(), (hash(&text), note.rev()));
            }
        }
        if whole.state != was {
            self.keep_state(one, &whole.state)?;
        }
        let (text, ..) = whole.index();
        next.index = match text.is_empty() {
            true => String::new(),
            false => text + "\n",
        };
        if next.index != index {
            write(&dir.join(INDEX), &next.index)?;
        }
        if next != base {
            private::save(&at, Some(&next))?;
        }
        let taken = !saved.is_empty() || !gone.is_empty();
        self.happened(one, saved, "save");
        self.happened(one, gone, "archive");
        Ok(taken)
    }

    /// 它在索引里自己多写的行：不是标题、不指着哪个文件的。
    fn lines_of(&self, index: &str, before: &str) -> Vec<String> {
        let old: BTreeSet<&str> = before.lines().map(str::trim).collect();
        (index.lines().map(str::trim))
            .filter(|line| !line.is_empty() && !line.starts_with('#') && !old.contains(line))
            .filter(|line| !line.contains("](") && !line.starts_with("---"))
            .map(|line| line.trim_start_matches(['-', '*', ' ']).to_string())
            .filter(|line| line.chars().count() > 3 && secret_line(line).is_none())
            .collect()
    }
}
