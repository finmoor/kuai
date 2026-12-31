//! 主机页的「来源」，和添加技能、添加 MCP 两页里按来源分的段（写的字、规则都在 [`fr_front::sources`]）。
//!
//! 界面拿着主机回的名单（[`Source`] 数组的 JSON）和各个来源回的（[`Got`] 的 JSON，一个来源一份）：看的几样是照它们
//! 算的函数，不联网；一个来源问一次，回来一个画一次。

use fr_core::protocol::CAP_SOURCES;
use fr_core::source::{Add, Ask, Items, Remove, Set, Source, What, method};
use fr_core::store::now_ms;
use fr_front::mcp::{McpDraft, market_draft};
use fr_front::sources::{self as front, Got, Have, SrcItem, SrcPage, SrcRemoval};
use fr_front::sync::Clock;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::app::{Core, CoreError};
use crate::ssh::runtime;

/// 一个技能从哪取：交给 [`Core::skills_fetch`]。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SrcSkill {
    pub source: String,
    pub path: String,
    pub only: String,
}

fn read<T: DeserializeOwned + Default>(text: &str) -> T {
    serde_json::from_str(text).unwrap_or_default()
}

fn gots(list: &[String]) -> Vec<Got> {
    list.iter().map(|one| read(one)).collect()
}

fn what(mcp: bool) -> What {
    match mcp {
        true => What::Mcp,
        false => What::Skill,
    }
}

/// 「来源」页；`offset` 是比世界时早几分钟。
#[uniffi::export]
pub fn source_home(sources: String, offset: i32) -> Vec<SrcItem> {
    let sources: Vec<Source> = read(&sources);
    let clock = Clock {
        now: now_ms(),
        offset,
    };
    front::home(&sources, clock)
}

/// 移除来源 `url` 的确认；`shelf` 是 `skills.list` 回的，没有的给空的。
#[uniffi::export]
pub fn source_removal(sources: String, url: String, shelf: String) -> Option<SrcRemoval> {
    let sources: Vec<Source> = read(&sources);
    let one = sources.iter().find(|one| one.url == url)?;
    Some(front::removal(one, &read(&shelf)))
}

/// 现在要问哪几个来源：各自交给 [`Core::source_items`]。`mcp`：添加 MCP 的那一页，不然是添加技能的。
#[uniffi::export]
pub fn source_asks(mcp: bool, sources: String, query: String, picked: String) -> Vec<String> {
    let sources: Vec<Source> = read(&sources);
    let asks = front::asks(what(mcp), &sources, &query, &picked);
    asks.iter().map(|ask| json!(ask).to_string()).collect()
}

/// 按来源分好的一页；`have` 是 `skills.list` 或 `mcp.list` 回的那一份。
#[uniffi::export]
pub fn source_page(
    mcp: bool,
    sources: String,
    got: Vec<String>,
    query: String,
    picked: String,
    have: String,
) -> SrcPage {
    let sources: Vec<Source> = read(&sources);
    let have = match mcp {
        true => Have::of(None, Some(&read(&have))),
        false => Have::of(Some(&read(&have)), None),
    };
    front::page(what(mcp), &sources, &gots(&got), &query, &picked, &have)
}

/// 点了一个技能；找不到的是 None。
#[uniffi::export]
pub fn source_skill(got: Vec<String>, url: String, index: u32) -> Option<SrcSkill> {
    let fetch = front::skill_at(&gots(&got), &url, index)?;
    Some(SrcSkill {
        source: fetch.source,
        path: fetch.path,
        only: fetch.only,
    })
}

/// 点了一个服务：要填的。不能自动添加的是 None。
#[uniffi::export]
pub fn source_service(
    got: Vec<String>,
    query: String,
    url: String,
    index: u32,
) -> Option<McpDraft> {
    let one = front::service_at(&gots(&got), &query, &url, index)?;
    market_draft(&one)
}

/// 同一个来源的下一页 `more` 接在 `old` 后面，回接好的一份。
#[uniffi::export]
pub fn source_more(old: String, more: String) -> String {
    let (mut old, more): (Got, Got) = (read(&old), read(&more));
    front::append(&mut old.items, more.items);
    json!(old).to_string()
}

impl Core {
    fn source_ask<T: DeserializeOwned + Send + 'static>(
        &self,
        host: &str,
        method: &str,
        params: Value,
    ) -> Result<T, CoreError> {
        let conn = self.live(host)?;
        Ok(runtime().block_on(conn.mcp(method, params))?)
    }
}

#[uniffi::export]
impl Core {
    /// 主机页有没有「来源」一行：连着、主机有这项功能。
    pub fn can_sources(&self, host: String) -> bool {
        (self.inner.conn_of(&host)).is_some_and(|conn| conn.can(CAP_SOURCES))
    }

    /// 名单；`refresh`：各个来源重新读一遍。
    pub fn source_list(&self, host: String, refresh: bool) -> Result<String, CoreError> {
        let ask = json!({ "refresh": refresh });
        let sources: Vec<Source> = self.source_ask(&host, method::LIST, ask)?;
        Ok(json!(sources).to_string())
    }

    /// 添加：读得到内容才加。`header`、`value` 是它要的请求头，不用的给空的。
    pub fn source_add(
        &self,
        host: String,
        url: String,
        header: String,
        value: String,
        auto: bool,
    ) -> Result<(), CoreError> {
        let ask = json!(Add {
            url,
            header,
            value,
            auto,
        });
        let _: Source = self.source_ask(&host, method::ADD, ask)?;
        Ok(())
    }

    /// `skills`：从它装的技能一起删。
    pub fn source_remove(&self, host: String, url: String, skills: bool) -> Result<(), CoreError> {
        let ask = json!(Remove { url, skills });
        let _: Value = self.source_ask(&host, method::REMOVE, ask)?;
        Ok(())
    }

    /// 公开目录开着没有。
    pub fn source_switch(&self, host: String, url: String, on: bool) -> Result<(), CoreError> {
        let ask = json!(Set {
            url,
            off: Some(!on),
            auto: None,
        });
        let _: Source = self.source_ask(&host, method::SET, ask)?;
        Ok(())
    }

    /// 自动加入新增的技能。
    pub fn source_join(&self, host: String, url: String, auto: bool) -> Result<(), CoreError> {
        let ask = json!(Set {
            url,
            off: None,
            auto: Some(auto),
        });
        let _: Source = self.source_ask(&host, method::SET, ask)?;
        Ok(())
    }

    /// 问一个来源（[`source_asks`]）；`next` 是上一页给的。没问成的，原因在里面。
    pub fn source_items(&self, host: String, ask: String, next: String) -> String {
        let ask = Ask {
            next,
            ..read::<Ask>(&ask)
        };
        let items = self.source_ask::<Items>(&host, method::ITEMS, json!(ask));
        let got = Got {
            url: ask.url,
            items: items.unwrap_or_else(|err| Items {
                error: err.to_string(),
                ..Items::default()
            }),
        };
        json!(got).to_string()
    }
}
