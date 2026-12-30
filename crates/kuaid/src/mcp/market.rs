//! 在官方的 MCP 目录里搜（[`fr_core::mcp_market`]）：只发搜的那几个字。同一个词十分钟内不再问。

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fr_core::i18n::tr;
use fr_core::mcp_market::{self, Listed};
use fr_plugin::curl::{self, Ask};

use crate::sync::LockExt as _;

const FRESH: Duration = Duration::from_secs(600);
/// 记着几个词的
const KEPT: usize = 30;
const SLOW: Duration = Duration::from_secs(20);

static FOUND: Mutex<VecDeque<(String, Instant, Vec<Listed>)>> = Mutex::new(VecDeque::new());

pub fn search(query: &str) -> Result<Vec<Listed>, String> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let known = |all: &VecDeque<(String, Instant, Vec<Listed>)>| {
        (all.iter())
            .find(|(asked, at, _)| *asked == query && at.elapsed() < FRESH)
            .map(|(.., list)| list.clone())
    };
    if let Some(list) = known(&FOUND.locked()) {
        return Ok(list);
    }
    let ask = Ask {
        url: &mcp_market::search(&query),
        host: "registry.modelcontextprotocol.io",
        headers: &[("Accept", "application/json")],
        body: None,
        limit: SLOW,
        most: 8 << 20,
    };
    let got = curl::send(&ask).map_err(|err| err.said())?;
    if got.status != 200 {
        return Err(format!("HTTP {}", got.status));
    }
    let list = mcp_market::read(&got.body).ok_or_else(|| tr("内容无法识别"))?;
    let mut all = FOUND.locked();
    all.retain(|(asked, ..)| *asked != query);
    all.push_back((query, Instant::now(), list.clone()));
    while all.len() > KEPT {
        all.pop_front();
    }
    Ok(list)
}
