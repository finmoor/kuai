//! 记忆和别的主机同步（[`fr_core::ledger`]，一条一个）：正文、归档没有、置顶。开没开、整理到哪了各台自己的；只在这台主机上
//! 的项目（没有远端仓库）、像有密钥的不同步。
//!
//! 没开记忆的项目，同步来的照样存、照样报，不然账上会当成删了。

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;

use fr_core::i18n::tr;
use fr_core::ledger::{self, Fields, Item};
use fr_core::memory::{Kind, Note, Wrong, is_name};
use fr_core::project;
use serde_json::{Value, json};

use super::{Memory, One, fresh_one, write};
use crate::replica::homes::{Held, Home, Swap};
use crate::sync::LockExt as _;

/// 一共最多同步多少正文：再多的不同步，新的在前
const MOST: usize = 4 << 20;

/// 账上的编号里是哪个项目：键的摘要。各台一样。
fn sum_of(key: &str) -> String {
    fr_core::mcp::digest_of(key)[..12].to_string()
}

fn text(fields: &Fields, name: &str) -> String {
    let value = fields.get(name).and_then(Value::as_str);
    value.unwrap_or_default().to_string()
}

fn fields_of(one: &One, note: &Note, archived: bool, pinned: bool) -> Fields {
    let mut fields = Fields::from([
        ("project".to_string(), json!(one.key)),
        ("about".to_string(), json!(note.about)),
        ("kind".to_string(), json!(note.kind)),
        ("text".to_string(), json!(note.text)),
        ("at".to_string(), json!(note.at)),
    ]);
    for (name, value) in [
        ("by", &note.by),
        ("quote", &note.quote),
        ("title", &note.title),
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

impl Memory {
    /// 变没变：开着的页面据此重读。
    pub fn mark(&self) -> String {
        self.version.load(Ordering::Relaxed).to_string()
    }

    /// 这台要同步的几个项目。
    fn shared(&self) -> Vec<One> {
        let kept = self.kept.locked().get().clone();
        (kept.projects.into_iter())
            .filter(|one| !project::is_own(&one.key))
            .collect()
    }

    pub fn read_sync(&self) -> Result<Home, String> {
        self.kept
            .locked()
            .ready()
            .map_err(|err| format!("{err:#}"))?;
        let mut all = Vec::new();
        for one in self.shared() {
            let whole = self.whole(&one);
            for note in &whole.notes {
                let key = ledger::key(
                    ledger::MEMORY,
                    &format!("{}-{}", sum_of(&one.key), note.name),
                );
                let archived = whole.state.archived.contains(&note.name);
                let pinned = whole.state.pinned.contains(&note.name);
                all.push((
                    note.at,
                    key,
                    fields_of(&one, note, archived, pinned),
                    note.wrong(),
                ));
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

    pub fn put_sync(&self, swap: &Swap) -> Result<Option<Fields>, Held> {
        let step = swap.step;
        let bad = || Held::Failed(tr("内容无法识别").to_string());
        let id = ledger::id_of(&step.key);
        let (sum, name) = (id.get(..12), id.get(13..));
        let (Some(sum), Some(name)) = (sum, name.filter(|name| is_name(name))) else {
            return Err(bad());
        };
        self.kept.locked().ready()?;
        let one = match self
            .shared()
            .into_iter()
            .find(|one| sum_of(&one.key) == sum)
        {
            Some(one) => one,
            // 这台还没有这个项目的
            None => {
                let key = (step.to.as_ref()).map_or(String::new(), |to| text(to, "project"));
                if step.to.is_none() {
                    return Ok(None);
                }
                if sum_of(&key) != sum || project::is_own(&key) {
                    return Err(bad());
                }
                let made = project::Project {
                    name: project::name_of(&key).to_string(),
                    key,
                    was: Vec::new(),
                };
                let one = fresh_one(&made, String::new());
                self.keep(&one)?;
                one
            }
        };
        let after = {
            let _work = self.work.locked();
            let mut whole = self.whole(&one);
            let mine = |whole: &super::Whole| {
                let note = whole.get(name)?;
                let archived = whole.state.archived.contains(name);
                Some(fields_of(
                    &one,
                    note,
                    archived,
                    whole.state.pinned.contains(name),
                ))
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
                    if whole.get(name).is_some() {
                        std::fs::remove_file(self.note_file(&one, name))
                            .map_err(anyhow::Error::from)?;
                    }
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
            mine(&self.whole(&one))
        };
        self.version.fetch_add(1, Ordering::Relaxed);
        if one.on
            && let Err(err) = self.align(&one, true)
        {
            crate::daemon::log(&format!("Memory for {}: {err:#}", one.name));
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
