//! 最近看过的对话的内容（[`fr_front::recent`]）。

use fr_core::agent::State;
use fr_front::recent::Recent;
use fr_term::term_board::TermId;
use gpui_kit::{App, BorrowAppContext as _, Global};

/// 哪个对话：会话（子任务的另有编号）、只读的不是、开在哪个目录（会话的编号会重新用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Key {
    pub id: TermId,
    pub archived: bool,
    pub dir: String,
}

#[derive(Default)]
struct Store(Recent<Key>);

impl Global for Store {}

pub(super) fn put(key: Key, state: State, cx: &mut App) {
    cx.default_global::<Store>();
    cx.update_global::<Store, _>(|store, _| store.0.put(key, state));
}

pub(super) fn get(key: &Key, cx: &App) -> Option<State> {
    cx.try_global::<Store>()?.0.get(key)
}
