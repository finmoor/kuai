//! 记忆和别的主机同步（[`fr_core::ledger`]，一条一个）：正文、归档没有、置顶，按项目的编号（[`crate::projects`]）；开关、
//! 使用范围、自动整理各台一份（[`Memory::read_set`]）。整理到哪了各台自己的；只在这台主机上的项目（没有远端仓库，也没和别的主机上的共用）、标了仅此主机的、像有密钥的
//! 不同步。
//!
//! 没在用的项目，同步来的照样存、照样报，不然账上会当成删了。

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;

use fr_core::i18n::tr;
use fr_core::ledger::{self, Fields, Item};
use fr_core::memory::{Kind, Note, Range, Setup, Wrong, is_name};
use serde_json::{Value, json};

use super::{Kept, Memory, One, write};
use crate::replica::homes::{Held, Home, Swap};
use crate::sync::LockExt as _;

/// 一共最多同步多少正文：再多的不同步，新的在前
const MOST: usize = 4 << 20;

fn text(fields: &Fields, name: &str) -> String {
    let value = fields.get(name).and_then(Value::as_str);
    value.unwrap_or_default().to_string()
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
    ] {
        if !value.is_empty() {
            fields.insert(name.into(), json!(value));
        }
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
    fields.extend(skip.chain(pick).map(|name| (name, json!(true))));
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
    kept.skip = list(SKIP);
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

    /// 要同步的几个编号。
    fn shared(&self) -> Vec<String> {
        let kept = self.kept.locked().get().clone();
        let view = self.around.projects.view();
        (kept.projects.into_iter())
            .map(|one| one.id)
            .filter(|id| !view.is_own(id))
            .collect()
    }

    pub fn read_sync(&self) -> Result<Home, String> {
        self.kept
            .locked()
            .ready()
            .map_err(|err| format!("{err:#}"))?;
        let mut all = Vec::new();
        for id in self.shared() {
            let whole = self.raw(&id);
            for note in whole.notes.iter().filter(|note| !note.only_here) {
                let key = ledger::key(ledger::MEMORY, &format!("{id}-{}", note.name));
                let archived = whole.state.archived.contains(&note.name);
                let pinned = whole.state.pinned.contains(&note.name);
                let fields = fields_of(note, archived, pinned);
                all.push((note.at, key, fields, note.wrong()));
            }
        }
        all.sort_by(|a, b| (b.0, &a.1).cmp(&(a.0, &b.1)));
        let mut home = Home::default();
        let mut used = 0;
        for (_, key, fields, wrong) in all {
            used += text(&fields, "text").len() + 200;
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

    /// 只在这台的 `note` 换个名称，标上重名。
    fn give_way(&self, one: &One, whole: &mut super::Whole, note: Note) -> anyhow::Result<()> {
        let old = note.name.clone();
        let name = whole.free(&old);
        let note = Note {
            name: name.clone(),
            ..note
        };
        self.write_note(one, &note)?;
        self.drop_note(one, &old)?;
        let state = &mut whole.state;
        for set in [&mut state.archived, &mut state.pinned] {
            if set.remove(&old) {
                set.insert(name.clone());
            }
        }
        state.clash.insert(name);
        self.keep_state(one, &whole.state)?;
        whole.notes.retain(|one| one.name != old);
        whole.notes.push(note);
        Ok(())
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
        if !self.shared().iter().any(|one| one == id) {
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
            // 只在这台的不在账上：别处删的不是它，别处同名的来了它让开
            if let Some(here) = whole.get(name).filter(|note| note.only_here).cloned() {
                match (&step.from, &step.to) {
                    (Some(_), _) => return Err(Held::Moved),
                    (None, None) => return Ok(None),
                    (None, Some(_)) => self.give_way(&one, &mut whole, here)?,
                }
            }
            let mine = |whole: &super::Whole| {
                let note = whole.get(name)?;
                let archived = whole.state.archived.contains(name);
                Some(fields_of(note, archived, whole.state.pinned.contains(name)))
            };
            if mine(&whole) != step.from {
                return Err(Held::Moved);
            }
            let was = whole.state.clone();
            whole.state.archived.remove(name);
            whole.state.pinned.remove(name);
            // 盖掉以前留一份
            if let Some(old) = whole
                .get(name)
                .filter(|_| step.to.as_ref() != step.from.as_ref())
            {
                let new = step.to.as_ref().map(|to| text(to, "text"));
                if new.as_deref() != Some(&old.text) {
                    self.leave(&one, old);
                }
            }
            match &step.to {
                None => {
                    self.drop_note(&one, name)?;
                }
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
                        only_here: false,
                    };
                    if note.wrong().is_some_and(|wrong| wrong != Wrong::Quote) {
                        return Err(bad());
                    }
                    self.write_note(&one, &note)?;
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
            mine(&self.raw(id))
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

    /// 被别处的盖掉的留在 `history/`，最多 50 份。
    fn leave(&self, one: &One, note: &Note) {
        let dir = self.dir(one).join("history");
        let at = fr_core::store::now_ms();
        let _ = write(&dir.join(format!("{at}-{}.md", note.name)), &note.write());
        let kept: BTreeSet<_> = (std::fs::read_dir(&dir).into_iter().flatten().flatten())
            .map(|entry| entry.path())
            .collect();
        for old in kept.iter().take(kept.len().saturating_sub(50)) {
            let _ = std::fs::remove_file(old);
        }
    }
}
