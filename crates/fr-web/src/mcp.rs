//! 「设置 › MCP」给界面的（规则、写的字都在 [`fr_front::mcp`]）。`board` 都是 `mcp.*` 回的那一份（JSON），
//! `checking` 是正在检查的几个的编号。

use fr_core::mcp::{Adopted, Board, Entry, Logging};
use fr_front::mcp::{self as front, McpAllow, McpChosen, McpDraft, McpPick};
use fr_front::sync::Clock;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json as value;
use wasm_bindgen::prelude::*;

use crate::{answer, bad, json};

fn read<T: DeserializeOwned>(text: &str) -> Result<T, JsError> {
    serde_json::from_str(text).map_err(bad)
}

fn told<T: Serialize>(board: &str, tell: impl FnOnce(&Board) -> T) -> Result<String, JsError> {
    Ok(json(&tell(&read(board)?)))
}

/// 清单页（[`front::McpPage`]）。
#[wasm_bindgen]
pub fn mcp_page(board: &str, checking: Vec<String>) -> Result<String, JsError> {
    told(board, |board| front::page(board, &checking))
}

/// 另一台主机 `host` 上单有的（[`front::there`]）。
#[wasm_bindgen]
pub fn mcp_there(board: &str, host: &str, checking: Vec<String>) -> Result<String, JsError> {
    told(board, |board| front::there(board, host, &checking))
}

/// 一台主机和它的清单（[`front::McpPlace`]）；`board` 是那台回的那一份，没读到的是空的。
#[derive(Deserialize)]
struct Place {
    name: String,
    board: String,
    checking: Vec<String>,
    note: String,
}

/// 各台的清单 `places`（JSON）交给 `tell`。
fn placed<T: Serialize>(
    places: &str,
    tell: impl FnOnce(&[front::McpPlace]) -> T,
) -> Result<String, JsError> {
    let places: Vec<Place> = read(places)?;
    let boards: Vec<Option<Board>> = (places.iter())
        .map(|place| match place.board.as_str() {
            "" => Ok(None),
            board => read(board).map(Some),
        })
        .collect::<Result<_, _>>()?;
    let all: Vec<_> = (places.iter().zip(&boards))
        .map(|(place, board)| front::McpPlace {
            name: &place.name,
            board: board.as_ref(),
            checking: &place.checking,
            note: &place.note,
        })
        .collect();
    Ok(json(&tell(&all)))
}

/// 一个服务在各台主机上：「主机」一段的各行、依次登录哪几台、哪几台还没检查过。
#[wasm_bindgen]
pub fn mcp_hosts(id: &str, places: &str) -> Result<String, JsError> {
    placed(places, |places| {
        let fresh = places.iter().map(|place| front::unchecked(id, place));
        value!({
            "list": front::hosts(id, places),
            "logins": front::logins(id, places),
            "unchecked": fresh.collect::<Vec<_>>(),
        })
    })
}

/// 清单的各行，别的主机上的事（[`front::elsewhere`]）：编号 → 写什么。
#[wasm_bindgen]
pub fn mcp_elsewhere(board: &str, places: &str) -> Result<String, JsError> {
    let board: Board = read(board)?;
    placed(places, |places| {
        let said = (front::page(&board, &[]).rows.into_iter())
            .map(|row| (row.id.clone(), front::elsewhere(&row, places)));
        said.collect::<std::collections::BTreeMap<_, _>>()
    })
}

/// 登录的窗口里的字、列的几台（[`front::McpSteps`]）。
#[wasm_bindgen]
pub fn mcp_steps(text: &str, names: Vec<String>, at: u32, opened: bool) -> String {
    json(&front::steps(text, &names, at, opened))
}

/// 左栏的个数、点（[`front::McpSide`]）。
#[wasm_bindgen]
pub fn mcp_side(board: &str) -> Result<String, JsError> {
    told(board, front::side)
}

/// 要检查的几个。
#[wasm_bindgen]
pub fn mcp_checkable(board: &str) -> Result<Vec<String>, JsError> {
    Ok(front::checkable(&read(board)?))
}

/// `after` 里新来的：接着检查这几个。
#[wasm_bindgen]
pub fn mcp_added(before: &str, after: &str) -> Result<Vec<String>, JsError> {
    Ok(front::added(&read(before)?, &read(after)?))
}

/// 单个服务那一页（[`front::McpOne`]）；没有的是 null。`now` 是现在（毫秒），`offset` 是时区比 UTC 快几分钟。
#[wasm_bindgen]
pub fn mcp_one(
    board: &str,
    id: &str,
    checking: Vec<String>,
    now: f64,
    offset: i32,
) -> Result<String, JsError> {
    let clock = Clock {
        now: now as u64,
        offset,
    };
    told(board, |board| front::one(board, id, &checking, clock))
}

/// 使用范围（[`front::McpRange`]）：`only` 是选着的几个项目，所有项目的不给。
#[wasm_bindgen]
pub fn mcp_range(board: &str, only: Option<Vec<String>>) -> Result<String, JsError> {
    told(board, |board| front::range(board, only.as_deref()))
}

/// 添加页，照输入框里的字（[`front::McpAdd`]）。
#[wasm_bindgen]
pub fn mcp_add(board: &str, text: &str) -> Result<String, JsError> {
    told(board, |board| front::add(board, text))
}

/// 要加的那一条：粘贴的第 `index` 条，或者（`text` 空着）常用的 `common`。
fn wanted(text: &str, index: u32, common: &str) -> Result<Entry, JsError> {
    let found = match common.is_empty() {
        true => front::pasted(text, index),
        false => front::common(common),
    };
    found.ok_or_else(|| bad("nothing to add"))
}

/// 添加的对话框（[`McpDraft`]）。
#[wasm_bindgen]
pub fn mcp_draft_new(text: &str, index: u32, common: &str) -> Result<String, JsError> {
    Ok(json(&front::draft_new(&wanted(text, index, common)?)))
}

/// 不用填的直接加：`mcp.save` 的参数。
#[wasm_bindgen]
pub fn mcp_save_new(text: &str, index: u32, common: &str) -> Result<String, JsError> {
    Ok(json(&front::save_entry(&wanted(text, index, common)?)))
}

/// 编辑的对话框；没有的、由插件提供的是 null。
#[wasm_bindgen]
pub fn mcp_draft_edit(board: &str, id: &str) -> Result<String, JsError> {
    told(board, |board| front::draft_edit(board, id))
}

/// 对话框里跟着填的变的几样（[`front::McpCheck`]）。
#[wasm_bindgen]
pub fn mcp_check(board: &str, draft: &str) -> Result<String, JsError> {
    let draft: McpDraft = read(draft)?;
    told(board, |board| front::check(board, &draft))
}

/// 填好的收成 `mcp.save` 的参数：`{ok}`，没填对的是 `{error}`。
#[wasm_bindgen]
pub fn mcp_save(board: &str, draft: &str) -> Result<String, JsError> {
    Ok(answer(front::save(&read(board)?, &read(draft)?)))
}

/// 由 Kuai 接管的对话框（[`front::McpAdopt`]），多一个 `ask`：交给 `mcp.adopt` 的参数。`only` 是只接管这一行
/// （[`front::McpOwn::key`]），空着是全部。
#[wasm_bindgen]
pub fn mcp_adopting(board: &str, only: &str, chosen: &str) -> Result<String, JsError> {
    let chosen: Vec<McpChosen> = read(chosen)?;
    told(board, |board| {
        value!({
            "view": front::adopting(board, only, &chosen),
            "ask": front::adopt_items(board, only, &chosen),
        })
    })
}

/// `mcp.adopt`、`mcp.drop` 回的逐条写成字（[`front::McpTook`]）。
#[wasm_bindgen]
pub fn mcp_took(adopted: &str) -> Result<String, JsError> {
    let adopted: Adopted = read(adopted)?;
    Ok(json(&front::took(&adopted)))
}

/// 单独重试一条（[`front::McpTook::pick`]）：`mcp.adopt` 的参数。
#[wasm_bindgen]
pub fn mcp_retry(pick: &str) -> Result<String, JsError> {
    let pick: McpPick = read(pick)?;
    Ok(json(&front::retry(&pick)))
}

/// 从各程序自己的配置里去掉一行：确认框，和交给 `mcp.drop` 的 `ask`；没有的是 null。
#[wasm_bindgen]
pub fn mcp_dropping(board: &str, key: &str) -> Result<String, JsError> {
    told(board, |board| {
        let view = front::dropping(board, key)?;
        Some(value!({ "view": view, "ask": front::drop_items(board, key) }))
    })
}

/// 把程序自己配的同名服务并过来：确认框，和交给 `mcp.adopt` 的 `ask`；移不了的是 null。
#[wasm_bindgen]
pub fn mcp_takeover(board: &str, id: &str, program: &str) -> Result<String, JsError> {
    told(board, |board| {
        let view = front::takeover(board, id, program)?;
        let ask = front::takeover_items(board, id, program);
        Some(value!({ "view": view, "ask": ask }))
    })
}

/// 开始、停止往一家程序的配置文件里写的确认框（[`front::McpAsk`]）。
#[wasm_bindgen]
pub fn mcp_agree(board: &str, program: &str, on: bool) -> Result<String, JsError> {
    told(board, |board| front::agree(board, program, on))
}

/// 删除的确认框。
#[wasm_bindgen]
pub fn mcp_removal(board: &str, id: &str, also: &str) -> Result<String, JsError> {
    told(board, |board| front::removal(board, id, also))
}

/// 确认 AI 加的，`renew` 是换成新版（[`McpAllow`]）；`method`、`ask` 是点了按钮要调的。
#[wasm_bindgen]
pub fn mcp_allow(board: &str, id: &str, renew: bool) -> Result<String, JsError> {
    told(board, |board| {
        let view: McpAllow = match renew {
            true => front::renew(board, id)?,
            false => front::allow(board, id)?,
        };
        let (method, ask) = front::allowed(&view);
        Some(value!({ "view": view, "method": method, "ask": ask }))
    })
}

/// 登录的窗口（[`front::McpLogin`]）：`started` 是 `mcp.login` 回的，`heard` 是有人在收回调。
#[wasm_bindgen]
pub fn mcp_login(name: &str, started: &str, heard: bool) -> Result<String, JsError> {
    let started: Logging = read(started)?;
    Ok(json(&front::login(name, &started, heard)))
}

/// 没人收回调时交给 `mcp.login` 的地址：浏览器打不开，网址由人粘贴回来。
#[wasm_bindgen]
pub fn mcp_redirect() -> String {
    fr_core::oauth::redirect(fr_core::oauth::PORT)
}

/// 登记好的客户端存进服务里：`mcp.save` 的参数；没有这个服务的是 null。
#[wasm_bindgen]
pub fn mcp_login_client(
    board: &str,
    id: &str,
    client: &str,
    secret: &str,
) -> Result<String, JsError> {
    Ok(json(&front::login_client(
        &read::<Board>(board)?,
        id,
        client,
        secret,
    )))
}
