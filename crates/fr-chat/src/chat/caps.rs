//! 各台主机上 Claude、Codex、OpenCode 的能力（模型、思考深度、模式，见 [`Caps`]）：新建会话页列模型用，
//! 问过的记着，再打开页面时先照记着的列、悄悄再问一次。kuaid 那边也存着，头一次问才要启动程序，几秒。

use std::collections::{HashMap, HashSet};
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
struct CapsBook {
    states: HashMap<Key, CapsState>,
    /// 正在问的
    asking: HashSet<Key>,
}

impl Global for CapsBook {}

fn key(machine: &str, agent: Program, command: &str) -> Key {
    (machine.to_string(), agent, command.trim().to_string())
}

/// 主机 `machine` 上程序 `command`（空的是程序本名）的能力；还没问过是 None。
pub fn get(machine: &str, agent: Program, command: &str, cx: &App) -> Option<CapsState> {
    cx.try_global::<CapsBook>()?
        .states
        .get(&key(machine, agent, command))
        .cloned()
}

/// 去问一次。读到过的照旧列着，问到了换上；`refresh` 时不用主机上存着的，也不再列原来的。主机回的是旧的，再等它
/// 重问完。问完了全部窗口重画。
pub fn load(
    conn: Arc<Connection>,
    machine: &str,
    agent: Program,
    command: &str,
    refresh: bool,
    cx: &mut App,
) {
    let key = key(machine, agent, command);
    let book = cx.default_global::<CapsBook>();
    if !book.asking.insert(key.clone()) {
        return;
    }
    if refresh || !matches!(book.states.get(&key), Some(CapsState::Ready(_))) {
        book.states.insert(key.clone(), CapsState::Loading);
    }
    let mut ask = CapsAsk {
        agent,
        command: key.2.clone(),
        refresh,
        wait: false,
    };
    cx.spawn(async move |cx| {
        loop {
            let got = conn.agent_caps(&ask).await;
            let again = matches!(&got, Ok(reply) if reply.stale) && !ask.wait;
            cx.update(|cx| {
                let book = cx.default_global::<CapsBook>();
                let known = matches!(book.states.get(&key), Some(CapsState::Ready(_)));
                match got {
                    Ok(reply) => {
                        (book.states).insert(key.clone(), CapsState::Ready(reply.caps));
                    }
                    Err(err) => {
                        log::info!("Could not list models for {}: {err:#}", agent.name);
                        // 列着的照旧列着
                        if !known {
                            let why = CapsState::Failed(format!("{err:#}"));
                            book.states.insert(key.clone(), why);
                        }
                    }
                }
                if !again {
                    book.asking.remove(&key);
                }
                cx.refresh_windows();
            });
            if !again {
                return;
            }
            ask.wait = true;
        }
    })
    .detach();
}
