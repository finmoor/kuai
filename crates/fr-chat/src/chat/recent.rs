//! 最近看过的几个对话的内容，只在内存里：换走再换回来先画上次的，主机的那份到了再换上。网络慢的时候不用对着
//! 空白等。

use fr_core::agent::{State, Status};
use fr_term::term_board::TermId;
use gpui_kit::{App, BorrowAppContext as _, Global};

/// 留几个
const KEEP: usize = 16;
/// 一个最多留多少条：和主机先发的那份一样多，换上时停在原处
const ITEMS: usize = fr_core::agent::SNAPSHOT_ITEMS;

/// 哪个对话：会话（子任务的另有编号）、只读的不是、开在哪个目录（会话的编号会重新用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Key {
    pub id: TermId,
    pub archived: bool,
    pub dir: String,
}

/// 从最久没看的到刚看过的。
#[derive(Default)]
struct Recent(Vec<(Key, State)>);

impl Global for Recent {}

impl Recent {
    fn put(&mut self, key: Key, mut state: State) {
        self.0.retain(|(own, _)| *own != key);
        // 过一会儿就不对的不留：在不在干活、在问什么
        state.asks.clear();
        state.info.status = Status::Idle;
        state.info.subs.clear();
        state.info.queued.clear();
        state.info.doing.clear();
        state.info.turn = None;
        state.info.wait = None;
        state.info.compacting = None;
        state.info.unseen = false;
        let over = state.items.len().saturating_sub(ITEMS);
        state.items.drain(..over);
        state.first += over;
        if state.items.is_empty() {
            return;
        }
        self.0.push((key, state));
        let over = self.0.len().saturating_sub(KEEP);
        self.0.drain(..over);
    }
}

pub(super) fn put(key: Key, state: State, cx: &mut App) {
    cx.default_global::<Recent>();
    cx.update_global::<Recent, _>(|recent, _| recent.put(key, state));
}

pub(super) fn get(key: &Key, cx: &App) -> Option<State> {
    let recent = cx.try_global::<Recent>()?;
    (recent.0.iter())
        .find(|(own, _)| own == key)
        .map(|(_, state)| state.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::agent::{Body, Item};

    fn key(term: &str) -> Key {
        Key {
            id: TermId {
                machine: "m".into(),
                term: term.into(),
            },
            archived: false,
            dir: "/w".into(),
        }
    }

    fn talk(count: usize) -> State {
        let item = |at: usize| Item {
            id: format!("i{at}"),
            body: Body::Assistant {
                text: at.to_string(),
            },
            ..Item::default()
        };
        let mut state = State {
            items: (0..count).map(item).collect(),
            ..State::default()
        };
        state.info.status = Status::Running;
        state
    }

    #[test]
    fn 留最近的几个_各留最后一段_空的不留() {
        let mut recent = Recent::default();
        recent.put(key("empty"), talk(0));
        assert!(recent.0.is_empty());
        recent.put(key("long"), talk(ITEMS + 5));
        let (_, long) = &recent.0[0];
        assert_eq!((long.items.len(), long.first), (ITEMS, 5));
        assert_eq!(long.items[0].id, "i5");
        assert_eq!(long.info.status, Status::Idle);
        for at in 0..KEEP - 1 {
            recent.put(key(&at.to_string()), talk(1));
        }
        // 又看了一次：不是最久没看的了
        recent.put(key("long"), talk(2));
        recent.put(key("last"), talk(1));
        assert_eq!(recent.0.len(), KEEP);
        assert!(recent.0.iter().any(|(own, _)| *own == key("long")));
        assert!(!recent.0.iter().any(|(own, _)| *own == key("0")));
    }
}
