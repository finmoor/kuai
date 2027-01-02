//! 记忆和别的主机同步（[`fr_core::ledger`]，一条一个）：正文、归档没有、置顶，按项目的编号（[`crate::projects`]）；开关、
//! 使用范围、自动整理各台一份（[`Memory::read_set`]）。全部主机的都同步，只在一台上的项目、只用于一台的也是：别的主机只存着、
//! 列得出来（见 [`super`]）。整理到哪了各台自己的；像有密钥的不同步。
//!
//! 没在用的项目，同步来的照样存、照样报，不然账上会当成删了。

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::Ordering;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::ledger::{self, Fields, Item};
use fr_core::memory::{Kind, Note, Opened, Other, Range, Settle, Setup, Wrong, is_name};
use serde_json::{Value, json};

use super::{Denied, Kept, Memory, One, files, gone, write};
use crate::replica::homes::{Held, Home, Swap};
use crate::sync::LockExt as _;

/// 两台各改了一份时，被较新的盖掉的放在这个目录里，文件名是 `时刻-名称`。盖掉的那台留下，再同步给各台
const OTHERS: &str = "others";

/// 它们在账上一份一格，格子是时刻，内容是整个文件
const OTHER: &str = "other.";

/// 一共最多同步多少正文：再多的不同步，新的在前
const MOST: usize = 4 << 20;

fn text(fields: &Fields, name: &str) -> String {
    let value = fields.get(name).and_then(Value::as_str);
    value.unwrap_or_default().to_string()
}

fn past(fields: Option<&Fields>) -> Vec<String> {
    let past = fields.and_then(|fields| fields.get("past"));
    past.and_then(|past| serde_json::from_value(past.clone()).ok())
        .unwrap_or_default()
}

fn fields_of(note: &Note, archived: bool, pinned: bool) -> Fields {
    let mut fields = Fields::from([
        ("about".to_string(), json!(note.about)),
        ("kind".to_string(), json!(note.kind)),
        ("text".to_string(), json!(note.text)),
        ("at".to_string(), json!(note.at)),
    ]);
    for (name, value) in [
        ("by", &note.by),
        ("quote", &note.quote),
        ("title", &note.title),
        ("host", &note.host),
        ("only", &note.only),
    ] {
        if !value.is_empty() {
            fields.insert(name.into(), json!(value));
        }
    }
    if !note.past.is_empty() {
        fields.insert("past".into(), json!(note.past));
    }
    for (name, on) in [("archived", archived), ("pinned", pinned)] {
        if on {
            fields.insert(name.into(), json!(true));
        }
    }
    fields
}

/// 名单在账上每个项目一格：几台同时排除、选了不同的，都留着
const SKIP: &str = "skip.";
const PICK: &str = "pick.";
/// 关掉的程序也一家一格
const OFF: &str = "off.";

/// 各台共用的几样，和默认一样的不写。
fn set_of(kept: &Kept) -> Fields {
    let plain = Setup::default();
    let mut fields = Fields::new();
    let picked = kept.range == Range::Picked;
    for (name, on) in [
        ("on", kept.on),
        ("takes", kept.takes),
        ("picked", picked),
        ("auto", kept.setup.auto),
    ] {
        if on {
            fields.insert(name.into(), json!(true));
        }
    }
    if kept.setup.every != plain.every {
        fields.insert("every".into(), json!(kept.setup.every));
    }
    if kept.setup.floor != plain.floor {
        fields.insert("floor".into(), json!(kept.setup.floor));
    }
    if let Some(model) = &kept.setup.model {
        fields.insert("model".into(), json!(model));
    }
    let skip = kept.skip.iter().map(|id| format!("{SKIP}{id}"));
    let pick = (kept.picked.iter().flatten()).map(|id| format!("{PICK}{id}"));
    let off = kept.off.iter().map(|id| format!("{OFF}{id}"));
    fields.extend((skip.chain(pick).chain(off)).map(|name| (name, json!(true))));
    fields
}

/// [`set_of`] 反过来。
fn take_set(kept: &mut Kept, fields: &Fields) {
    let on = |name: &str| fields.get(name) == Some(&json!(true));
    let list = |head: &str| -> BTreeSet<String> {
        (fields.keys())
            .filter_map(|name| Some(name.strip_prefix(head)?.to_string()))
            .filter(|id| on(&format!("{head}{id}")))
            .collect()
    };
    let number = |name: &str| fields.get(name).and_then(Value::as_u64);
    let plain = Setup::default();
    (kept.on, kept.takes) = (on("on"), on("takes"));
    kept.range = match on("picked") {
        true => Range::Picked,
        false => Range::All,
    };
    (kept.skip, kept.off) = (list(SKIP), list(OFF));
    let picked = list(PICK);
    kept.picked = (kept.range == Range::Picked || !picked.is_empty()).then_some(picked);
    kept.setup = Setup {
        auto: on("auto"),
        every: number("every").map_or(plain.every, |hours| hours.clamp(1, 24 * 30) as u32),
        floor: number("floor").map_or(plain.floor, |left| left.min(95) as u8),
        model: (fields.get("model")).and_then(|one| serde_json::from_value(one.clone()).ok()),
    };
}

impl Memory {
    /// 开关、使用范围、自动整理。都是默认的不记。
    pub fn read_set(&self) -> Option<Item> {
        let fields = set_of(self.kept.locked().get());
        (!fields.is_empty()).then(|| Item {
            key: ledger::key(ledger::MEMORY_SET, "all"),
            fields,
            since: None,
        })
    }

    /// 别的主机改了开关这些。导入、对齐要读盘，留给 [`super::start`] 的线程。
    pub fn put_set(&self, swap: &Swap) -> Result<Option<Fields>, Held> {
        let mut kept = self.kept.locked();
        kept.ready()?;
        let some = |fields: Fields| (!fields.is_empty()).then_some(fields);
        if some(set_of(kept.get())) != swap.step.from {
            return Err(Held::Moved);
        }
        let to = swap.step.to.clone().unwrap_or_default();
        kept.change(|kept| take_set(kept, &to))?;
        let now = some(set_of(kept.get()));
        drop(kept);
        self.version.fetch_add(1, Ordering::Relaxed);
        self.restless.store(true, Ordering::Relaxed);
        Ok(now)
    }

    /// 变没变：开着的页面据此重读。
    pub fn mark(&self) -> String {
        self.version.load(Ordering::Relaxed).to_string()
    }

    /// 有内容的几个编号。
    fn filed(&self) -> Vec<String> {
        let kept = self.kept.locked().get().clone();
        kept.projects.into_iter().map(|one| one.id).collect()
    }

    /// 这一条在账上的样子，连同被盖掉的几份。
    fn told(&self, id: &str, whole: &super::Whole, note: &Note) -> Fields {
        let archived = whole.state.archived.contains(&note.name);
        let pinned = whole.state.pinned.contains(&note.name);
        let mut fields = fields_of(note, archived, pinned);
        for (stem, text, _) in files(&self.root.join(id).join(OTHERS)) {
            let Some((at, name)) = stem.split_once('-') else {
                continue;
            };
            let secret = || matches!(Note::read(name, &text).wrong(), Some(Wrong::Secret(_)));
            if name == note.name && !secret() {
                fields.insert(format!("{OTHER}{at}"), json!(text));
            }
        }
        fields
    }

    /// 被盖掉的几份照 `to` 的：多了的写上，`from` 里有、`to` 里没有的是在别处恢复了、不要了。
    fn put_others(&self, id: &str, name: &str, from: &Fields, to: &Fields) -> Result<()> {
        let file = |field: &str| {
            let at = field.strip_prefix(OTHER)?;
            let fine = (1..=20).contains(&at.len()) && at.bytes().all(|b| b.is_ascii_digit());
            let dir = self.root.join(id).join(OTHERS);
            fine.then(|| dir.join(format!("{at}-{name}.md")))
        };
        for (field, text) in to {
            if let (Some(file), Some(text)) = (file(field), text.as_str())
                && from.get(field) != to.get(field)
            {
                write(&file, text)?;
            }
        }
        for file in (from.keys().filter(|field| !to.contains_key(*field))).filter_map(|f| file(f)) {
            let _ = std::fs::remove_file(file);
        }
        Ok(())
    }

    pub fn read_sync(&self) -> Result<Home, String> {
        self.kept
            .locked()
            .ready()
            .map_err(|err| format!("{err:#}"))?;
        let mut all = Vec::new();
        for id in self.filed() {
            let whole = self.raw(&id);
            for note in &whole.notes {
                let key = ledger::key(ledger::MEMORY, &format!("{id}-{}", note.name));
                all.push((note.at, key, self.told(&id, &whole, note), note.wrong()));
            }
        }
        all.sort_by(|a, b| (b.0, &a.1).cmp(&(a.0, &b.1)));
        let mut home = Home::default();
        let mut used = 0;
        for (_, key, fields, wrong) in all {
            let others = fields.keys().filter(|name| name.starts_with(OTHER));
            let others: usize = others.map(|name| text(&fields, name).len()).sum();
            used += text(&fields, "text").len() + others + 200;
            // 不同步的说一声「看不到」：不说的当成删了
            if used > MOST || matches!(wrong, Some(Wrong::Secret(_))) {
                home.aside.blind.insert(key);
                continue;
            }
            home.items.push(Item {
                key,
                fields,
                since: None,
            });
        }
        Ok(home)
    }

    pub fn put_sync(&self, swap: &Swap) -> Result<Option<Fields>, Held> {
        let step = swap.step;
        let bad = || Held::Failed(tr("内容无法识别").to_string());
        let key = ledger::id_of(&step.key);
        let (Some(id), Some(name)) = (key.get(..12), key.get(13..)) else {
            return Err(bad());
        };
        if !is_name(name) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad());
        }
        self.kept.locked().ready()?;
        if !self.filed().iter().any(|one| one == id) {
            // 这台还没有这个项目的
            if step.to.is_none() {
                return Ok(None);
            }
            self.kept.locked().change(|kept| {
                if !kept.projects.iter().any(|one| one.id == id) {
                    kept.projects.push(One {
                        id: id.to_string(),
                        ..One::default()
                    });
                }
            })?;
        }
        // 只管这个编号下的，不和共用的合起来
        let one = One {
            id: id.to_string(),
            ..One::default()
        };
        let after = {
            let _work = self.work.locked();
            let mut whole = self.raw(id);
            let mine = |whole: &super::Whole| Some(self.told(id, whole, whole.get(name)?));
            if mine(&whole) != step.from {
                return Err(Held::Moved);
            }
            // 收得下才动手
            let note = match &step.to {
                None => None,
                Some(to) => {
                    let kind = to.get("kind").cloned().unwrap_or_default();
                    let note = Note {
                        name: name.to_string(),
                        about: text(to, "about"),
                        kind: serde_json::from_value(kind).unwrap_or(Kind::Project),
                        by: text(to, "by"),
                        at: to.get("at").and_then(Value::as_u64).unwrap_or(0),
                        quote: text(to, "quote"),
                        title: text(to, "title"),
                        text: text(to, "text"),
                        host: text(to, "host"),
                        only: text(to, "only"),
                        past: past(Some(to)),
                    };
                    if note.wrong().is_some_and(|wrong| wrong != Wrong::Quote) {
                        return Err(bad());
                    }
                    Some(note)
                }
            };
            let was = whole.state.clone();
            whole.state.archived.remove(name);
            whole.state.pinned.remove(name);
            // 盖掉以前留一份。在这台上改的、别处的又不是从它改来的，是两台各改了一份：标出来给人看
            let mut fresh = None;
            if let Some(old) = whole
                .get(name)
                .filter(|_| step.to.as_ref() != step.from.as_ref())
            {
                let new = step.to.as_ref().map(|to| text(to, "text"));
                let rev = old.rev();
                let from_it = past(step.to.as_ref()).contains(&rev);
                if new.as_deref() != Some(&old.text) {
                    let clash = new.is_some() && !from_it && old.host == self.machine();
                    let at = self.leave(&one, old, if clash { OTHERS } else { "history" });
                    fresh = clash.then_some(at);
                }
            }
            match step.to.as_ref().zip(note) {
                None => {
                    self.drop_note(&one, name)?;
                }
                Some((to, note)) => {
                    let file = self.dir(&one).join("notes").join(format!("{name}.md"));
                    write(&file, &note.file())?;
                    let from = step.from.clone().unwrap_or_default();
                    self.put_others(id, name, &from, to)?;
                    let on = |name: &str| to.get(name) == Some(&json!(true));
                    if on("archived") {
                        whole.state.archived.insert(name.to_string());
                    }
                    if on("pinned") {
                        whole.state.pinned.insert(name.to_string());
                    }
                }
            }
            if whole.state != was {
                self.keep_state(&one, &whole.state)?;
            }
            let mut after = mine(&self.raw(id));
            // 这次留下的算这台接着改的：下回记账时发给各台
            if let (Some(after), Some(at)) = (&mut after, fresh) {
                after.remove(&format!("{OTHER}{at}"));
            }
            after
        };
        self.version.fetch_add(1, Ordering::Relaxed);
        let using = self.live().into_iter();
        for one in using.filter(|one| one.all.iter().any(|one| one == id)) {
            if let Err(err) = self.align(&one, true) {
                crate::daemon::log(&format!("Memory for {}: {err:#}", one.name));
            }
        }
        Ok(after)
    }

    /// 被别处的盖掉的留在 `dir` 里，最多 50 份。回留下的时刻。
    fn leave(&self, one: &One, note: &Note, dir: &str) -> u64 {
        let dir = self.dir(one).join(dir);
        let at = fr_core::store::now_ms();
        let _ = write(&dir.join(format!("{at}-{}.md", note.name)), &note.file());
        let kept: BTreeSet<_> = (std::fs::read_dir(&dir).into_iter().flatten().flatten())
            .map(|entry| entry.path())
            .collect();
        for old in kept.iter().take(kept.len().saturating_sub(50)) {
            let _ = std::fs::remove_file(old);
        }
        at
    }

    /// 编号 `id` 下文件 `file` 的、被较新的盖掉的几份，新的在前。
    pub(super) fn others(&self, id: &str, file: &str) -> Vec<Other> {
        let mut found: Vec<Other> = (files(&self.root.join(id).join(OTHERS)).into_iter())
            .filter(|(stem, ..)| stem.split_once('-').is_some_and(|(_, name)| name == file))
            .map(|(stem, text, _)| {
                let mut note = Note::read(file, &text);
                self.placed(&mut note.only);
                Other {
                    id: stem,
                    writer: self.named(&note.host),
                    note,
                }
            })
            .collect();
        found.sort_by(|a, b| b.id.cmp(&a.id));
        found
    }

    /// 正本 `path` 不在了：文件 `file` 的几份也不要了。
    pub(super) fn forget(&self, path: &Path, file: &str) {
        let Some(dir) = path.parent().and_then(Path::parent) else {
            return;
        };
        let id = dir.file_name().unwrap_or_default().to_string_lossy();
        for other in self.others(&id, file) {
            let _ = std::fs::remove_file(dir.join(OTHERS).join(format!("{}.md", other.id)));
        }
    }

    /// 打开一条。
    pub(super) fn opened(&self, one: &One, name: &str) -> Result<Opened> {
        let (whole, seats) = self.seats(one);
        let note = whole.get(name).ok_or_else(gone)?.clone();
        Ok(Opened {
            others: (seats.iter().filter(|seat| seat.name == name))
                .flat_map(|seat| self.others(&seat.id, &seat.file))
                .collect(),
            writer: self.named(&note.host),
            note,
        })
    }

    /// 被盖掉的那一份：换回来（现在的留在 `history/`），或者不要了。
    pub(super) fn settle(&self, one: &One, ask: &Settle) -> Result<()> {
        let (whole, seats) = self.seats(one);
        let all: Vec<(&str, Other)> = (seats.iter().filter(|seat| seat.name == ask.name))
            .flat_map(|seat| {
                let others = self.others(&seat.id, &seat.file).into_iter();
                others.map(|other| (seat.id.as_str(), other))
            })
            .collect();
        let found = all.iter().find(|(_, other)| other.id == ask.id);
        let other = found.ok_or_else(gone)?.1.clone();
        let content = |note: &Note| {
            let name = String::new();
            Note {
                name,
                ..note.clone()
            }
            .rev()
        };
        let same = content(&other.note);
        if ask.take {
            let now = whole.get(&ask.name).ok_or_else(gone)?;
            let note = Note {
                name: ask.name.clone(),
                at: super::now(),
                host: self.machine().to_string(),
                ..other.note
            };
            self.leave(one, now, "history");
            self.put_any(one, note, &now.rev()).map_err(Denied::said)?;
        }
        // 内容一样的几份一起了结
        for (id, one) in all.iter().filter(|(_, one)| content(&one.note) == same) {
            let file = format!("{}.md", one.id);
            std::fs::remove_file(self.root.join(id).join(OTHERS).join(file))?;
        }
        Ok(())
    }
}
