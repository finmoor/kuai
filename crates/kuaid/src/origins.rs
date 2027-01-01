//! `source.*`：来源的名单（[`fr_core::source`]），插件、技能、MCP 共用一份，存在插件那边（`native/library.rs`）。
//!
//! 会话里的 AI 只能加一个来源：自动加入新增的技能不再逐个问人，由人来开；改设置、移除也只能人来。

use std::sync::Arc;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::source::{Add, Ask, ListAsk, Remove, Set, method as m};
use fr_core::tf;
use serde_json::{Value, json};

use crate::conn::Shared;

/// 只能人来的。
fn person_only(method: &str, params: &Value) -> bool {
    match method {
        m::SET | m::REMOVE => true,
        m::ADD => params.get("auto").is_some_and(|auto| auto != false),
        _ => false,
    }
}

/// `by_ai`：会话里的 AI 发来的。
pub fn request(shared: &Arc<Shared>, method: &str, params: Value, by_ai: bool) -> Result<Value> {
    if by_ai && person_only(method, &params) {
        let why = tr("需由用户在 Kuai 中操作");
        return Err(ApiError::new(ErrorCode::Denied, why).into());
    }
    fn read<T: serde::de::DeserializeOwned>(params: Value) -> Result<T> {
        serde_json::from_value(params).map_err(|err| {
            ApiError::new(ErrorCode::BadRequest, tf!("参数无效：{err}", err = err)).into()
        })
    }
    let failed = |why: String| anyhow::Error::from(ApiError::new(ErrorCode::Failed, why));
    let plugins = shared.native.plugins();
    let made = match method {
        m::LIST => {
            let ask: ListAsk = read(params)?;
            let mut rows = plugins.library.rows(ask.refresh);
            rows.extend(shared.native.catalog_rows());
            return Ok(serde_json::to_value(rows)?);
        }
        m::ITEMS => {
            let ask: Ask = read(params)?;
            // 一个来源读不成不是整页的错：写在它那一段里
            let items = (shared.native.catalog_items(&ask))
                .unwrap_or_else(|| plugins.library.items(&ask))
                .unwrap_or_else(|error| fr_core::source::Items {
                    error,
                    ..Default::default()
                });
            return Ok(serde_json::to_value(items)?);
        }
        m::ADD => {
            let ask: Add = read(params)?;
            let row = plugins.add_source(&ask).map_err(failed)?;
            json!(row)
        }
        m::SET => {
            let ask: Set = read(params)?;
            json!(plugins.library.set(&ask).map_err(failed)?)
        }
        m::REMOVE => {
            let ask: Remove = read(params)?;
            plugins.remove_source(&ask.url).map_err(failed)?;
            if let Some(lib) = crate::skills::lib() {
                lib.left(&ask.url, ask.skills)?;
            }
            Value::Null
        }
        _ => {
            let why = tf!("未知方法：{method}", method);
            return Err(ApiError::new(ErrorCode::UnknownMethod, why).into());
        }
    };
    // 开着自动加入的，从现在算起
    if let Some(lib) = crate::skills::lib() {
        std::thread::spawn(move || lib.join_new());
    }
    shared.replica.changed();
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 会话里的_ai_不能开自动加入_不能改名单() {
        let only = |method: &str, params: Value| person_only(method, &params);
        assert!(!only(m::ADD, json!({ "url": "a/b" })));
        assert!(!only(m::ADD, json!({ "url": "a/b", "auto": false })));
        assert!(only(m::ADD, json!({ "url": "a/b", "auto": true })));
        assert!(only(m::SET, json!({ "url": "a/b", "auto": true })));
        assert!(only(m::REMOVE, json!({ "url": "a/b" })));
        assert!(!only(m::LIST, json!({})) && !only(m::ITEMS, json!({})));
    }
}
