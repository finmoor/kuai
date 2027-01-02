//! 「设置 › 记忆」、右侧栏点开的同一份给界面的（规则、写的字都在 [`fr_front::memory`]）。`shelf` 是 `memory.list` 回的，
//! `book` 是 `memory.book` 回的，`place` 是它们里面的一个项目（JSON）；`now` 是现在（毫秒），`offset` 是时区比 UTC 快几分钟。

use fr_front::memory::{self as front, MemDraft, MemSet};
use fr_front::sync::Clock;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::*;

use crate::{bad, json};

fn read<T: DeserializeOwned>(text: &str) -> Result<T, JsError> {
    serde_json::from_str(text).map_err(bad)
}

fn clock(now: f64, offset: i32) -> Clock {
    Clock {
        now: now as u64,
        offset,
    }
}

/// 清单页（[`front::MemHome`]）。
#[wasm_bindgen]
pub fn mem_home(shelf: &str, query: &str) -> Result<String, JsError> {
    Ok(json(&front::home(&read(shelf)?, query)))
}

/// 左栏的个数、点（[`front::MemSide`]）。
#[wasm_bindgen]
pub fn mem_side(shelf: &str) -> Result<String, JsError> {
    Ok(json(&front::side(&read(shelf)?)))
}

/// 自动整理的设置（[`front::MemSetup`]）；`setting` 是 `oneshot.get` 回的，空着是还没读到。
#[wasm_bindgen]
pub fn mem_setup(setup: &str, setting: &str) -> Result<String, JsError> {
    let setting = match setting.is_empty() {
        true => None,
        false => Some(read(setting)?),
    };
    Ok(json(&front::setup(&read(setup)?, setting.as_ref())))
}

/// 「使用的模型」下面那句。
#[wasm_bindgen]
pub fn mem_model_note(shelf: &str, setting: &str) -> Result<String, JsError> {
    let setting: Option<fr_core::oneshot::Setting> = serde_json::from_str(setting).ok();
    Ok(front::model_note(&read(shelf)?, setting.as_ref()))
}

/// 改了一样以后的设置，交给 `memory.setup`。
#[wasm_bindgen]
pub fn mem_set(setup: &str, change: &str) -> Result<String, JsError> {
    let change: MemSet = read(change)?;
    Ok(json(&front::set(&read(setup)?, &change)))
}

/// 一个项目（[`front::MemBook`]）。
#[wasm_bindgen]
pub fn mem_book(book: &str, now: f64, offset: i32) -> Result<String, JsError> {
    Ok(json(&front::book(&read(book)?, clock(now, offset))))
}

/// 搜出来的（[`front::MemItem`] 的数组）。
#[wasm_bindgen]
pub fn mem_found(book: &str, now: f64, offset: i32) -> Result<String, JsError> {
    Ok(json(&front::found(&read(book)?, clock(now, offset))))
}

/// 右侧栏「记忆」那一行的右边。
#[wasm_bindgen]
pub fn mem_seat(book: &str) -> Result<String, JsError> {
    Ok(front::seat(&read(book)?))
}

/// 一条（[`front::MemNote`]）：`note` 是 `memory.read` 回的；`book` 空着的不提路径、地址的事。
#[wasm_bindgen]
pub fn mem_note(note: &str, book: &str, now: f64, offset: i32) -> Result<String, JsError> {
    let book = match book.is_empty() {
        true => None,
        false => Some(read(book)?),
    };
    let clock = clock(now, offset);
    Ok(json(&front::note(&read(note)?, book.as_ref(), clock)))
}

/// 能选的分类（[`front::MemKind`] 的数组）。
#[wasm_bindgen]
pub fn mem_kinds() -> String {
    json(&front::kinds())
}

/// 说明、内容都写了，能保存。
#[wasm_bindgen]
pub fn mem_ready(draft: &str) -> Result<bool, JsError> {
    let draft: MemDraft = read(draft)?;
    Ok(front::ready(&draft))
}

/// 交给 `memory.save` 的。
#[wasm_bindgen]
pub fn mem_save(key: &str, draft: &str) -> Result<String, JsError> {
    let draft: MemDraft = read(draft)?;
    Ok(json(&front::save(key, &draft)))
}

/// 删除的确认框（[`front::MemAsk`]），`also` 是别的主机跟着删的那一句。
#[wasm_bindgen]
pub fn mem_removal(about: &str, also: &str) -> String {
    json(&front::removal(about, also))
}

/// 开总开关的对话框（[`front::MemOn`]）。
#[wasm_bindgen]
pub fn mem_turning_on(shelf: &str) -> Result<String, JsError> {
    Ok(json(&front::turning_on(&read(shelf)?)))
}

/// 关总开关的确认框（[`front::MemAsk`]）。
#[wasm_bindgen]
pub fn mem_turning_off() -> String {
    json(&front::turning_off())
}

/// 名单里现在有的几个（编号的数组）。
#[wasm_bindgen]
pub fn mem_chosen(shelf: &str) -> Result<String, JsError> {
    Ok(json(&front::chosen(&read(shelf)?)))
}

/// 「与其他项目共用…」（[`front::MemPeers`]）；`peers` 是 `memory.peers` 回的。
#[wasm_bindgen]
pub fn mem_peers(peers: &str) -> Result<String, JsError> {
    Ok(json(&front::peers(&read(peers)?)))
}

/// 选成 `on` 以后会怎样，一句话。
#[wasm_bindgen]
pub fn mem_sharing(peers: &str, on: Vec<String>) -> Result<String, JsError> {
    Ok(front::sharing(&read(peers)?, &on))
}

/// 交给 `memory.share` 的。
#[wasm_bindgen]
pub fn mem_share(peers: &str, on: Vec<String>) -> Result<String, JsError> {
    Ok(json(&front::share(&read(peers)?, &on)))
}

/// 整理的对话框（[`front::MemTidy`]）；`session` 是从哪个会话点开的（标题）。
#[wasm_bindgen]
pub fn mem_tidying(place: &str, session: Option<String>) -> Result<String, JsError> {
    Ok(json(&front::tidying(&read(place)?, session.as_deref())))
}

/// 正在整理的是 `book` 这个项目：做到哪了（[`front::MemRun`]），每秒重算；不是的是空的。
#[wasm_bindgen]
pub fn mem_progress(book: &str, now: f64, offset: i32) -> Result<String, JsError> {
    let run = front::progress(&read(book)?, clock(now, offset));
    Ok(run.map_or(String::new(), |run| json(&run)))
}

/// 整理结果（[`front::MemTidied`]）。看着它做完的，`since` 是那一次什么时候开始的，`trouble` 是没成的原因；直接来看的是 0、空的。
#[wasm_bindgen]
pub fn mem_tidied(made: &str, since: f64, trouble: &str) -> Result<String, JsError> {
    Ok(json(&front::tidied(&read(made)?, since as u64, trouble)))
}

/// 「整理…」。
#[wasm_bindgen]
pub fn mem_tidy_label() -> String {
    front::tidy_label().into()
}
