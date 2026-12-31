//! 主机页的「记忆」、对话「详情」里的同一份（同电脑版「管理此主机」的那一页，写的字、规则都在 [`fr_front::memory`]）。
//!
//! 同「MCP」（[`crate::mcp`]）：界面拿着主机回的（[`Shelf`]、[`Book`] 的 JSON），看的几样是照它算的函数，不联网；读一条、
//! 改动的几样是 [`Core`] 的方法。`place` 是 [`Place`] 的 JSON，`offset` 是手机所在时区比 UTC 快几分钟。

use std::collections::HashMap;

use anyhow::anyhow;
use fr_core::agent::{CapsAsk, CapsReply};
use fr_core::memory::{Ask, Book, Note, Place, Shelf, Tidied, method};
use fr_core::oneshot::Setting;
use fr_core::program::Program;
use fr_core::protocol::{ApiError, CAP_MEMORY, ErrorCode};
use fr_core::store::now_ms;
use fr_front::memory::{
    self as front, MemAsk, MemBook, MemDraft, MemHome, MemItem, MemKind, MemNote, MemOn, MemPeers,
    MemSet, MemSetup, MemSide, MemTidied, MemTidy,
};
use fr_front::pick::{AiSource, PickItem};
use fr_front::sync::Clock;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::app::{Core, CoreError};
use crate::ssh::runtime;
use crate::start::ModelChoices;

/// 保存以后：写成的那一条的名字。主机上的已经变了的没写成，`clash` 是原因。
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct MemSaved {
    pub name: String,
    pub clash: String,
}

fn read<T: DeserializeOwned + Default>(text: &str) -> T {
    serde_json::from_str(text).unwrap_or_default()
}

fn text<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn clock(offset: i32) -> Clock {
    Clock {
        now: now_ms(),
        offset,
    }
}

/// 各个项目；`query` 是筛选框里写的。
#[uniffi::export]
pub fn mem_home(shelf: String, query: String) -> MemHome {
    front::home(&read(&shelf), &query)
}

/// 主机页那一行写的：开着几个项目、几个的索引满了。
#[uniffi::export]
pub fn mem_side(shelf: String) -> MemSide {
    front::side(&read(&shelf))
}

/// 清单里键是 `key` 的项目（[`Place`]）；没有的是 None。
#[uniffi::export]
pub fn mem_place(shelf: String, key: String) -> Option<String> {
    let shelf: Shelf = read(&shelf);
    (shelf.projects.iter())
        .find(|place| place.key == key)
        .map(text)
}

/// 这一个项目（[`Place`]）。
#[uniffi::export]
pub fn mem_place_of(book: String) -> String {
    text(&read::<Book>(&book).place)
}

/// 自动整理的设置；`setting` 是 [`Core::memory_programs`] 回的，还没读到是空的。
#[uniffi::export]
pub fn mem_setup(shelf: String, setting: String) -> MemSetup {
    let setting: Option<Setting> = serde_json::from_str(&setting).ok();
    front::setup(&read::<Shelf>(&shelf).setup, setting.as_ref())
}

/// 一个项目：`book` 是 [`Core::memory_book`] 回的。
#[uniffi::export]
pub fn mem_book(book: String, offset: i32) -> MemBook {
    front::book(&read(&book), clock(offset))
}

/// 搜出来的，连归档的一起。
#[uniffi::export]
pub fn mem_found(book: String, offset: i32) -> Vec<MemItem> {
    front::found(&read(&book), clock(offset))
}

/// 「详情」里「记忆」那一行的右边。
#[uniffi::export]
pub fn mem_seat(book: String) -> String {
    front::seat(&read(&book))
}

/// 能选的分类。
#[uniffi::export]
pub fn mem_kinds() -> Vec<MemKind> {
    front::kinds()
}

/// 说明、内容都写了，能保存。
#[uniffi::export]
pub fn mem_ready(draft: MemDraft) -> bool {
    front::ready(&draft)
}

/// 开总开关的弹层。
#[uniffi::export]
pub fn mem_turning_on(shelf: String) -> MemOn {
    front::turning_on(&read(&shelf))
}

/// 关总开关的确认。
#[uniffi::export]
pub fn mem_turning_off() -> MemAsk {
    front::turning_off()
}

/// 使用范围的名单能选的；`spaces`：目录在哪几个工作区。
#[uniffi::export]
pub fn mem_choices(shelf: String, spaces: HashMap<String, Vec<String>>) -> Vec<PickItem> {
    front::choices(&read(&shelf), |dir| {
        spaces.get(dir).cloned().unwrap_or_default()
    })
}

/// 名单里现在有的几个。
#[uniffi::export]
pub fn mem_chosen(shelf: String) -> Vec<String> {
    front::chosen(&read(&shelf))
}

/// 「与其他项目共用…」；`peers` 是 [`Core::memory_peers`] 回的。
#[uniffi::export]
pub fn mem_peers(peers: String) -> MemPeers {
    front::peers(&read(&peers))
}

/// 选成 `on` 以后会怎样。
#[uniffi::export]
pub fn mem_sharing(peers: String, on: Vec<String>) -> String {
    front::sharing(&read(&peers), &on)
}

/// 整理的弹层；`session` 是从哪个会话点开的（标题），不是的是 None。
#[uniffi::export]
pub fn mem_tidying(place: String, session: Option<String>, offset: i32) -> MemTidy {
    front::tidying(&read(&place), session.as_deref(), clock(offset))
}

/// 「整理…」。
#[uniffi::export]
pub fn mem_tidy_label() -> String {
    front::tidy_label().into()
}

impl Core {
    fn memory_ask<T: DeserializeOwned + Send + 'static>(
        &self,
        host: &str,
        method: &str,
        params: Value,
    ) -> anyhow::Result<T> {
        let conn = self.live(host)?;
        runtime().block_on(conn.mcp(method, params))
    }

    fn memory(&self, host: &str, method: &str, params: Value) -> Result<String, CoreError> {
        Ok(text(&self.memory_ask::<Shelf>(host, method, params)?))
    }
}

#[uniffi::export]
impl Core {
    /// 主机页有没有「记忆」一行：连着、主机有这项功能。
    pub fn can_memory(&self, host: String) -> bool {
        (self.inner.conn_of(&host)).is_some_and(|conn| conn.can(CAP_MEMORY))
    }

    pub fn memory_list(&self, host: String) -> Result<String, CoreError> {
        self.memory(&host, method::LIST, json!({}))
    }

    /// 一个项目：给键 `key`，或者主机上的目录 `dir`（不在哪个项目里的是 None）。`query` 不空的是搜。
    pub fn memory_book(
        &self,
        host: String,
        key: String,
        dir: String,
        query: String,
    ) -> Result<Option<String>, CoreError> {
        let ask = Ask { key, dir, query };
        match self.memory_ask::<Book>(&host, method::BOOK, json!(ask)) {
            Ok(book) => Ok(Some(text(&book))),
            Err(err) if ApiError::code_of(&err) == Some(ErrorCode::NotFound) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    pub fn memory_read(
        &self,
        host: String,
        key: String,
        name: String,
        offset: i32,
    ) -> Result<MemNote, CoreError> {
        let ask = json!({ "key": key, "name": name });
        let note: Note = self.memory_ask(&host, method::READ, ask)?;
        Ok(front::note(&note, clock(offset)))
    }

    /// 总开关。开的时候：`range` 是 [`fr_front::memory::MemOn::ranges`] 里的编号，`import` 是导不导 Claude Code 已有的。
    pub fn memory_switch(
        &self,
        host: String,
        on: bool,
        range: String,
        import: bool,
    ) -> Result<String, CoreError> {
        let ask = match on {
            true => json!({
                "on": true, "range": range, "take": if import { "copy" } else { "none" },
            }),
            false => json!({ "on": false }),
        };
        self.memory(&host, method::SWITCH, ask)
    }

    /// 使用范围：`all`、`picked`。
    pub fn memory_range(&self, host: String, range: String) -> Result<String, CoreError> {
        self.memory(&host, method::SWITCH, json!({ "range": range }))
    }

    /// 换掉整份名单（排除的，或者选着的）。
    pub fn memory_names(&self, host: String, names: Vec<String>) -> Result<String, CoreError> {
        self.memory(&host, method::SWITCH, json!({ "list": names }))
    }

    /// 一个项目用不用记忆。
    pub fn memory_use(&self, host: String, key: String, on: bool) -> Result<String, CoreError> {
        self.memory(&host, method::SWITCH, json!({ "key": key, "used": on }))
    }

    /// 各台主机上的项目，给 [`mem_peers`]。
    pub fn memory_peers(&self, host: String, key: String) -> Result<String, CoreError> {
        self.memory(&host, method::PEERS, json!({ "key": key }))
    }

    /// 换成和 `on` 里的几个共用（[`MemPeers::items`] 的编号）。
    pub fn memory_share(
        &self,
        host: String,
        peers: String,
        on: Vec<String>,
    ) -> Result<String, CoreError> {
        let ask = front::share(&read(&peers), &on);
        self.memory(&host, method::SHARE, json!(ask))
    }

    /// 自动整理的一项，换程序、模型。
    pub fn memory_set(
        &self,
        host: String,
        shelf: String,
        change: MemSet,
    ) -> Result<String, CoreError> {
        let next = front::set(&read::<Shelf>(&shelf).setup, &change);
        self.memory(&host, method::SETUP, json!(next))
    }

    /// 存一条，`draft` 里没有名字的是新建。
    pub fn memory_save(
        &self,
        host: String,
        key: String,
        draft: MemDraft,
    ) -> Result<MemSaved, CoreError> {
        let ask = json!(front::save(&key, &draft));
        match self.memory_ask::<Note>(&host, method::SAVE, ask) {
            Ok(note) => Ok(MemSaved {
                name: note.name,
                ..MemSaved::default()
            }),
            Err(err) if clashed(&err, &draft) => Ok(MemSaved {
                clash: format!("{err:#}"),
                ..MemSaved::default()
            }),
            Err(err) => Err(err.into()),
        }
    }

    /// `act`：`pin`、`unpin`、`archive`、`restore`、`here`、`everywhere`、`remove`。
    pub fn memory_change(
        &self,
        host: String,
        key: String,
        name: String,
        act: String,
    ) -> Result<String, CoreError> {
        let ask = json!({ "key": key, "names": [name], "act": act });
        self.memory(&host, method::CHANGE, ask)
    }

    /// 删除的确认，别的主机跟着删的也写上。`sync` 是 [`MemItem::sync`]。
    pub fn memory_removal(&self, host: String, about: String, sync: String) -> MemAsk {
        let also = match sync.is_empty() {
            true => String::new(),
            false => self.sync_also_gone(host, sync),
        };
        front::removal(&about, &also)
    }

    /// 导入 Claude Code 新增的。
    pub fn memory_import(&self, host: String, key: String) -> Result<String, CoreError> {
        self.memory(&host, method::IMPORT, json!({ "key": key }))
    }

    /// 开始整理 `place`：`scope` 是 [`fr_front::memory::MemTidy::scopes`] 里的编号，`session` 是从哪个会话点开的。
    pub fn memory_tidy(
        &self,
        host: String,
        place: String,
        scope: String,
        session: String,
    ) -> Result<String, CoreError> {
        let place: Place = read(&place);
        let scope = match scope.as_str() {
            "session" => json!({ "session": session }),
            scope => json!(scope),
        };
        self.memory(
            &host,
            method::TIDY,
            json!({ "key": place.key, "scope": scope }),
        )
    }

    pub fn memory_cancel(&self, host: String) -> Result<String, CoreError> {
        self.memory(&host, method::CANCEL, json!({}))
    }

    /// 上次整理的结果。
    pub fn memory_tidied(&self, host: String, key: String) -> Result<MemTidied, CoreError> {
        let made: Tidied = self.memory_ask(&host, method::TIDIED, json!({ "key": key }))?;
        Ok(front::tidied(&made))
    }

    /// 撤销几条，空着是全部；`accept` 是采用等着的。
    pub fn memory_undo(
        &self,
        host: String,
        key: String,
        steps: Vec<u32>,
        accept: bool,
    ) -> Result<MemTidied, CoreError> {
        let ask = json!({ "key": key, "steps": steps, "accept": accept });
        let made: Tidied = self.memory_ask(&host, method::UNDO, ask)?;
        Ok(front::tidied(&made))
    }

    /// 整理用得了的程序，给 [`mem_setup`]。
    pub fn memory_programs(&self, host: String) -> Result<String, CoreError> {
        let conn = self.live(&host)?;
        let setting = runtime().block_on(conn.oneshot())?;
        Ok(text(&setting))
    }

    /// `program` 有哪些模型，交给 [`crate::pick::ai_look`]。没问过的要启动程序问，几秒。
    pub fn memory_models(
        &self,
        host: String,
        program: String,
        command: String,
        refresh: bool,
        wait: bool,
    ) -> Result<ModelChoices, CoreError> {
        let conn = self.live(&host)?;
        let agent =
            Program::by_id(&program).ok_or_else(|| anyhow!("Unknown program: {program}"))?;
        let ask = CapsAsk {
            agent,
            command,
            refresh,
            wait,
        };
        let CapsReply { caps, stale } = runtime().block_on(conn.agent_caps(&ask))?;
        Ok(ModelChoices {
            stale,
            ..ModelChoices::of(&AiSource::Caps {
                caps: Box::new(caps),
                live: false,
            })
        })
    }
}

/// 改的那一条，主机上的已经不是照着改的那一版。
fn clashed(err: &anyhow::Error, draft: &MemDraft) -> bool {
    !draft.name.is_empty() && ApiError::code_of(err) == Some(ErrorCode::Conflict)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 几个函数接得住主机给的() {
        let shelf = json!({ "on": true, "skip": ["own"], "projects": [
            { "key": "k", "name": "web", "dir": "/src/web", "on": true, "count": 2, "left": 1 },
            { "key": "own", "name": "api", "dir": "/src/api", "own": 3 },
        ] })
        .to_string();
        assert_eq!(mem_home(shelf.clone(), "web".into()).rows.len(), 1);
        assert_eq!(mem_side(shelf.clone()).count, 1);
        assert!(mem_place(shelf.clone(), "gone".into()).is_none());
        let place = mem_place(shelf.clone(), "own".into()).expect("有这个项目");
        assert!(mem_turning_on(shelf.clone()).import.contains("3 条"));
        let spaces = HashMap::from([("/src/web".to_string(), vec!["w1".to_string()])]);
        assert_eq!(mem_choices(shelf.clone(), spaces)[0].groups, ["w1"]);
        assert_eq!(mem_chosen(shelf.clone()), ["own"]);
        let peers = json!({ "place": "k", "name": "web", "list": [
            { "machine": "m2", "host": "dev", "name": "web", "dir": "/w", "on": true, "sure": true },
        ] })
        .to_string();
        let view = mem_peers(peers.clone());
        assert_eq!(
            (&*view.on[0], &*view.items[0].note),
            ("m2//w", "/w · 同一仓库")
        );
        assert!(mem_sharing(peers, Vec::new()).starts_with("取消与 1 个项目共用"));
        assert_eq!(mem_tidying(place, Some("修登录".into()), 0).scopes.len(), 2);
        // 程序还没读到的，选程序那一处空着
        assert!(mem_setup(shelf, String::new()).programs.is_empty());
        let book =
            json!({ "place": { "key": "k", "on": true, "count": 1 }, "items": [{ "name": "a" }] });
        let book = book.to_string();
        assert_eq!(mem_book(book.clone(), 0).lives.len(), 1);
        assert_eq!(mem_found(book.clone(), 0).len(), 1);
        assert_eq!(mem_seat(book.clone()), "1");
        assert!(mem_place_of(book).contains(r#""key":"k""#));
    }
}
