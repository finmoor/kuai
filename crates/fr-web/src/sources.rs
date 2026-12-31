//! 「管理此主机 › 来源」，和添加技能、添加 MCP 两页里按来源分的段（规则、写的字都在 [`fr_front::sources`]）。
//! `sources` 都是 `source.list` 回的（JSON），`got` 是 [`Got`] 的数组：一个来源一份，没问成的写上 `items.error`。

use fr_core::source::{Source, What};
use fr_front::mcp::market_draft;
use fr_front::sources::{self as front, Got, Have};
use fr_front::sync::Clock;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::*;

use crate::{bad, json};

fn read<T: DeserializeOwned>(text: &str) -> Result<T, JsError> {
    serde_json::from_str(text).map_err(bad)
}

fn what(mcp: bool) -> What {
    match mcp {
        true => What::Mcp,
        false => What::Skill,
    }
}

/// 名单页（[`front::SrcItem`] 的数组）；`now` 是现在（毫秒），`offset` 是比世界时早几分钟。
#[wasm_bindgen]
pub fn source_home(sources: &str, now: f64, offset: i32) -> Result<String, JsError> {
    let sources: Vec<Source> = read(sources)?;
    let clock = Clock {
        now: now as u64,
        offset,
    };
    Ok(json(&front::home(&sources, clock)))
}

/// 移除来源 `url` 的确认框（[`front::SrcRemoval`]）；`shelf` 是 `skills.list` 回的。没有的是 null。
#[wasm_bindgen]
pub fn source_removal(sources: &str, url: &str, shelf: &str) -> Result<String, JsError> {
    let (sources, shelf): (Vec<Source>, _) = (read(sources)?, read(shelf)?);
    let one = sources.iter().find(|one| one.url == url);
    Ok(json(&one.map(|one| front::removal(one, &shelf))))
}

/// 现在要问哪几个来源：`source.items` 的参数，一个来源一份。`mcp`：添加 MCP 的那一页，不然是添加技能的。
#[wasm_bindgen]
pub fn source_asks(mcp: bool, sources: &str, query: &str, picked: &str) -> Result<String, JsError> {
    let sources: Vec<Source> = read(sources)?;
    Ok(json(&front::asks(what(mcp), &sources, query, picked)))
}

/// 按来源分好的一页（[`front::SrcPage`]）；`have` 是 `skills.list` 或 `mcp.list` 回的那一份。
#[wasm_bindgen]
pub fn source_page(
    mcp: bool,
    sources: &str,
    got: &str,
    query: &str,
    picked: &str,
    have: &str,
) -> Result<String, JsError> {
    let (sources, got): (Vec<Source>, Vec<Got>) = (read(sources)?, read(got)?);
    let have = match mcp {
        true => Have::of(None, Some(&read(have)?)),
        false => Have::of(Some(&read(have)?), None),
    };
    let page = front::page(what(mcp), &sources, &got, query, picked, &have);
    Ok(json(&page))
}

/// 点了一个技能：交给 `skills.fetch` 的；找不到的是 null。
#[wasm_bindgen]
pub fn source_skill(got: &str, url: &str, index: u32) -> Result<String, JsError> {
    let got: Vec<Got> = read(got)?;
    Ok(json(&front::skill_at(&got, url, index)))
}

/// 点了一个服务：要填的（[`fr_front::mcp::McpDraft`]）；不能自动添加的是 null。
#[wasm_bindgen]
pub fn source_service(got: &str, query: &str, url: &str, index: u32) -> Result<String, JsError> {
    let got: Vec<Got> = read(got)?;
    let one = front::service_at(&got, query, url, index);
    Ok(json(&one.as_ref().and_then(market_draft)))
}

/// 同一个来源的下一页 `more` 接在 `old` 后面（都是一份 [`Got`]），回接好的。
#[wasm_bindgen]
pub fn source_more(old: &str, more: &str) -> Result<String, JsError> {
    let (mut old, more): (Got, Got) = (read(old)?, read(more)?);
    front::append(&mut old.items, more.items);
    Ok(json(&old))
}
