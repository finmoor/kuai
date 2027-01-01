//! 插件读写项目记忆（`host.memory.*`）：清单里要写 `[grant] memory`，只看得到开着记忆的项目。写的标明是哪个插件。

use fr_core::i18n::tr;
use fr_core::memory::{Kind, Note, named, search};
use fr_core::uses::Access;
use fr_plugin::proto::{HostMemory, HostNote, HostNotes, HostProject, HostProjects};
use fr_plugin::rpc::{self, RpcError};
use serde_json::Value;

use super::{Act, Denied, Memory, One, Whole, now};

fn told(whole: &Whole, note: &Note, text: bool) -> HostNote {
    HostNote {
        name: note.name.clone(),
        about: note.about.clone(),
        kind: note.kind.code().into(),
        by: note.by.clone(),
        at: note.at,
        quote: note.quote.clone(),
        text: match text {
            true => note.text.clone(),
            false => String::new(),
        },
        archived: whole.state.archived.contains(&note.name),
        rev: note.rev(),
    }
}

fn wrong(text: impl Into<String>) -> RpcError {
    RpcError::new(RpcError::INVALID_PARAMS, text)
}

impl Memory {
    pub fn plugin(
        &self,
        plugin: &str,
        access: Access,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        let writes = matches!(method, "host.memory.save" | "host.memory.archive");
        if access == Access::None || (writes && access != Access::Write) {
            let need = if writes { "write" } else { "read" };
            return Err(RpcError::new(
                RpcError::DENIED,
                format!("清单未声明 [grant] memory = \"{need}\""),
            )
            .en(format!(
                "The manifest does not declare [grant] memory = \"{need}\""
            )));
        }
        if method == "host.memory.projects" {
            let shelf = self.shelf("");
            let projects = (shelf.projects.into_iter())
                .filter(|place| place.on)
                .map(|place| HostProject {
                    name: place.name,
                    dir: place.dir,
                    count: place.count,
                })
                .collect();
            return rpc::result(HostProjects { projects });
        }
        let mut ask: HostMemory = rpc::params(params)?;
        let one = (self.on(&ask.dir)).ok_or_else(|| {
            RpcError::new(RpcError::MISSING, tr("此项目未使用记忆"))
                .en("Project memory is not used in this project")
        })?;
        let whole = self.whole(&one).here();
        // 写的名称不合规的，照合规的找
        if let Some(name) = Some(named(&ask.name)).filter(|name| !name.is_empty()) {
            ask.name = name;
        }
        let missing = || {
            RpcError::new(RpcError::MISSING, format!("没有这一条：{}", ask.name))
                .en(format!("No such note: {}", ask.name))
        };
        match method {
            "host.memory.search" => {
                let live = whole.live();
                let found: Vec<&Note> = match ask.query.trim().is_empty() {
                    true => live.iter().collect(),
                    false => search(&whole.notes, &ask.query),
                };
                let notes = found.iter().map(|note| told(&whole, note, false)).collect();
                rpc::result(HostNotes { notes })
            }
            "host.memory.read" => {
                let note = whole.get(&ask.name).ok_or_else(missing)?;
                rpc::result(told(&whole, note, true))
            }
            "host.memory.save" => {
                let note = self.saved(plugin, &one, &whole, &ask)?;
                self.touched(&one);
                rpc::result(told(&self.whole(&one), &note, true))
            }
            "host.memory.archive" => {
                let note = whole.get(&ask.name).ok_or_else(missing)?;
                if note.rev() != ask.rev {
                    return Err(stale());
                }
                self.change(&one, std::slice::from_ref(&ask.name), Act::Archive, "")
                    .map_err(|err| RpcError::other(format!("{err:#}")))?;
                self.touched(&one);
                Ok(serde_json::json!({}))
            }
            _ => Err(RpcError::no_method(method)),
        }
    }

    fn saved(
        &self,
        plugin: &str,
        one: &One,
        whole: &Whole,
        ask: &HostMemory,
    ) -> Result<Note, RpcError> {
        let old = whole.get(&ask.name);
        let name = match old.is_none() && self.whole(one).get(&named(&ask.name)).is_some() {
            // 只用于别的主机的那条占着这个名称：它看不到，换一个
            true => self.whole(one).free(&named(&ask.name)),
            false => named(&ask.name),
        };
        let note = Note {
            name,
            about: ask.about.trim().to_string(),
            kind: Kind::read(&ask.kind),
            by: plugin.to_string(),
            at: now(),
            quote: match (ask.quote.trim(), old) {
                ("", Some(old)) => old.quote.clone(),
                (quote, _) => quote.to_string(),
            },
            title: old.map(|old| old.title.clone()).unwrap_or_default(),
            text: ask.text.trim().to_string(),
            host: self.around.projects.machine().to_string(),
            only: old.map(|old| old.only.clone()).unwrap_or_default(),
            past: Vec::new(),
        };
        if let Some(why) = note.wrong() {
            return Err(wrong(why.tell()));
        }
        self.put(one, note, &ask.rev).map_err(|err| match err {
            Denied::Wrong(why) => wrong(why.tell()),
            Denied::Stale(_) => stale(),
            Denied::Full => RpcError::new(RpcError::LIMIT, "此项目的记忆已满")
                .en("This project has too many notes"),
            Denied::Failed(err) => RpcError::other(format!("{err:#}")),
        })
    }
}

fn stale() -> RpcError {
    RpcError::new(RpcError::STALE, "已有这一条，且与 rev 不一致，请重新读取")
        .en("The note exists and does not match rev. Read it again")
}
