//! 「管理此主机 › 技能」给界面的（规则、写的字都在 [`fr_front::skills`]）。`shelf` 都是 `skills.*` 回的那一份（JSON）。

use fr_core::skills::{Fetched, Finding, Shelf, Shown};
use fr_front::skills::{self as front, Place};
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::*;

use crate::{bad, json};

fn read<T: DeserializeOwned>(text: &str) -> Result<T, JsError> {
    serde_json::from_str(text).map_err(bad)
}

fn told<T: Serialize>(shelf: &str, tell: impl FnOnce(&Shelf) -> T) -> Result<String, JsError> {
    Ok(json(&tell(&read(shelf)?)))
}

/// 清单页（[`front::SkillPage`]）。
#[wasm_bindgen]
pub fn skill_page(shelf: &str) -> Result<String, JsError> {
    told(shelf, front::page)
}

/// 另一台主机 `host` 上单有的（[`front::there`]）。
#[wasm_bindgen]
pub fn skill_there(shelf: &str, host: &str) -> Result<String, JsError> {
    told(shelf, |shelf| front::there(shelf, host))
}

/// 左栏的个数、点（[`front::SkillSide`]）。
#[wasm_bindgen]
pub fn skill_side(shelf: &str) -> Result<String, JsError> {
    told(shelf, front::side)
}

/// 单个技能那一页（[`front::SkillOne`]）；没有的是 null。
#[wasm_bindgen]
pub fn skill_one(shelf: &str, name: &str) -> Result<String, JsError> {
    told(shelf, |shelf| front::one(shelf, name))
}

/// 删除的确认框（[`front::SkillAsk`]），`also` 是别的主机跟着删的那一句。
#[wasm_bindgen]
pub fn skill_removal(shelf: &str, name: &str, also: &str) -> Result<String, JsError> {
    told(shelf, |shelf| front::removal(shelf, name, also))
}

/// 由 Kuai 接管各程序自有的一行（[`front::SkillAdopt`]）；链接失效的是 null。
#[wasm_bindgen]
pub fn skill_adopting(shelf: &str, paths: Vec<String>) -> Result<String, JsError> {
    told(shelf, |shelf| front::adopting(shelf, &paths))
}

/// 从 `source` 加时先问放哪（[`front::SkillWay`] 的数组）；不是此主机文件夹的是空的，不问。
#[wasm_bindgen]
pub fn skill_adding(source: &str) -> String {
    json(&front::adding(source))
}

/// 去掉各程序自有的一行的确认框（[`front::SkillAsk`]）。
#[wasm_bindgen]
pub fn skill_dropping(shelf: &str, paths: Vec<String>) -> Result<String, JsError> {
    told(shelf, |shelf| front::dropping(shelf, &paths))
}

/// 链接被人动过：恢复，还是保持现状（[`front::SkillMend`]）；没动过的是 null。
#[wasm_bindgen]
pub fn skill_mending(shelf: &str, name: &str, program: &str) -> Result<String, JsError> {
    told(shelf, |shelf| front::mending(shelf, name, program))
}

/// 整个来源的停止管理、删除（[`front::SkillRelease`]），`also` 同 [`skill_removal`]。
#[wasm_bindgen]
pub fn skill_releasing(shelf: &str, source: &str, also: &str) -> Result<String, JsError> {
    told(shelf, |shelf| front::releasing(shelf, source, also))
}

/// 确认会话里加的（[`front::SkillAllow`]）。
#[wasm_bindgen]
pub fn skill_allow(shelf: &str, name: &str) -> Result<String, JsError> {
    told(shelf, |shelf| front::allow(shelf, name))
}

/// 一个文件怎么显示（[`front::SkillText`]）：`shown` 是 `skills.read` 回的。
#[wasm_bindgen]
pub fn skill_text(file: &str, shown: &str) -> Result<String, JsError> {
    let shown: Shown = read(shown)?;
    Ok(json(&front::text(file, &shown)))
}

/// 正文里的链接指着这个技能里的哪个文件；没有的空着。
#[wasm_bindgen]
pub fn skill_linked(files: Vec<String>, file: &str, href: &str) -> String {
    front::linked(&files, file, href).unwrap_or_default()
}

/// 本地改过的，按文件合起来（[`front::SkillTouched`] 的数组）：`places` 是 [`Place`] 的数组。
#[wasm_bindgen]
pub fn skill_touched(places: &str) -> Result<String, JsError> {
    let places: Vec<Place> = read(places)?;
    Ok(json(&front::touched(&places)))
}

/// 更新的对话框（[`front::SkillUpdate`]）：`findings` 是 `skills.update` 回的那几处。
#[wasm_bindgen]
pub fn skill_updating(name: &str, changed: bool, findings: &str) -> Result<String, JsError> {
    let findings: Vec<Finding> = read(findings)?;
    Ok(json(&front::updating(name, changed, &findings)))
}

/// 添加页的框里写着的是什么（[`front::SkillTyped`]）。
#[wasm_bindgen]
pub fn skill_typed(text: &str) -> String {
    json(&front::typed(text))
}

/// 没搜时列的几个仓库（[`front::SkillSource`] 的数组）。
#[wasm_bindgen]
pub fn skill_sources() -> String {
    json(&front::sources())
}

/// 取回来的一批（[`front::SkillPick`]）：`fetched` 是 `skills.fetch` 回的，`picked` 是选着的几个。
#[wasm_bindgen]
pub fn skill_found(fetched: &str, picked: Vec<String>) -> Result<String, JsError> {
    let fetched: Fetched = read(fetched)?;
    Ok(json(&front::found(&fetched, &picked)))
}
