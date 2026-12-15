//! 各台主机上 Claude、Codex、OpenCode 的能力（模型、思考深度、模式，见 [`Caps`]）：新建会话页列模型用，
//! 问过的记着（kuaid 那边也记，还没开过会话的要启动程序问一次，几秒）。

use std::collections::HashMap;
use std::sync::Arc;

use fr_channel::Connection;
use fr_core::agent::{Caps, CapsAsk};
use fr_core::program::Program;
use gpui_kit::*;

/// 问到哪一步了。
#[derive(Clone, Debug)]
pub enum CapsState {
    Loading,
    Ready(Caps),
    Failed(String),
}

type Key = (String, Program, String);

#[derive(Default)]
struct CapsBook(HashMap<Key, CapsState>);

impl Global for CapsBook {}

fn key(machine: &str, agent: Program, command: &str) -> Key {
    (machine.to_string(), agent, command.trim().to_string())
}

/// 主机 `machine` 上程序 `command`（空的是程序本名）的能力；还没问过是 None。
pub fn get(machine: &str, agent: Program, command: &str, cx: &App) -> Option<CapsState> {
    cx.try_global::<CapsBook>()?
        .0
        .get(&key(machine, agent, command))
        .cloned()
}

/// 去问一次（`refresh`：问过的也重问）。问完了全部窗口重画。
pub fn load(
    conn: Arc<Connection>,
    machine: &str,
    agent: Program,
    command: &str,
    refresh: bool,
    cx: &mut App,
) {
    let key = key(machine, agent, command);
    let known = cx
        .try_global::<CapsBook>()
        .and_then(|book| book.0.get(&key));
    match known {
        Some(CapsState::Loading) => return,
        Some(CapsState::Ready(_)) if !refresh => return,
        _ => {}
    }
    cx.default_global::<CapsBook>()
        .0
        .insert(key.clone(), CapsState::Loading);
    let ask = CapsAsk {
        agent,
        command: key.2.clone(),
        refresh,
    };
    let call = conn.agent_caps(&ask);
    cx.spawn(async move |cx| {
        let state = match call.await {
            Ok(caps) => CapsState::Ready(caps),
            Err(err) => {
                log::info!("读不到 {} 的模型列表：{err:#}", agent.name);
                CapsState::Failed(format!("{err:#}"))
            }
        };
        cx.update(|cx| {
            cx.default_global::<CapsBook>().0.insert(key, state);
            cx.refresh_windows();
        });
    })
    .detach();
}
