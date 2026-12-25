//! 模型正说着时被打断、出了错，记录里都不写，画面上才看得到：替它写上这一轮怎么停的。说了下一句以后记录里自己补上，
//! 编号一样；出错的原话只有画面上有，留着。

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use fr_core::agent::{Body, Item, ItemStatus};
use fr_plugin::proto::{RecItem, Records, Stop};

use crate::records::blame;
use crate::view::Stopped;

/// 画面上看到的停下。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    how: Stopped,
    /// 什么时候看到的
    at: u64,
    /// 是哪一轮：看到以后读的这一次里最后一轮就是它
    turn: Option<u32>,
    /// 还画在屏幕上
    shown: bool,
}

/// 一次运行里停下的几轮。
#[derive(Default)]
pub struct Halts {
    /// 最后看到的那一次
    end: Option<End>,
    /// 读到过的最后一轮
    turn: u32,
    /// 画面上写着的出错原话：条目的编号 → 写什么
    errors: HashMap<String, Body>,
    /// 记录里还在跑的
    live: Vec<RecItem>,
}

impl Halts {
    /// 换了对话。头一次认出来的（`first`）：画面可能先看过了，看到的停下是它的。
    pub fn rebind(&mut self, first: bool) {
        *self = Halts {
            end: self.end.take().filter(|_| first),
            ..Halts::default()
        };
    }

    /// 读记录以前：手上看到的停下。
    pub fn seen(&self) -> Option<End> {
        self.end.clone()
    }

    /// 画面上现在写着的。是新看到的回真：记录要重新读。
    pub fn look(&mut self, how: Option<Stopped>) -> bool {
        match how {
            Some(how) => {
                if (self.end.as_ref()).is_some_and(|end| end.shown && end.how == how) {
                    return false;
                }
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                self.end = Some(End {
                    how,
                    at: now.map_or(0, |since| since.as_millis() as u64),
                    turn: None,
                    shown: true,
                });
                true
            }
            None => {
                // 画面上换掉了：没对上哪一轮的不要，下一次打断是新的一次
                self.end = (self.end.take())
                    .filter(|end| end.turn.is_some_and(|turn| turn > 0))
                    .map(|end| End {
                        shown: false,
                        ..end
                    });
                false
            }
        }
    }

    /// 读到的 `answer` 补上停下的那一轮。`seen` 是读之前看到的（[`Self::seen`]）。
    pub fn fill(&mut self, mut answer: Records, seen: Option<End>) -> Records {
        self.turn = match &answer.info {
            Some(info) => info.turn,
            None => (answer.items.iter().map(|one| one.item.turn))
                .fold(self.turn, |most, turn| most.max(turn)),
        };
        let ended = seen.map(|mut end| {
            let turn = *end.turn.get_or_insert(self.turn);
            if let Some(now) = &mut self.end
                && now.at == end.at
                && now.how == end.how
            {
                now.turn = end.turn;
            }
            if turn > 0 && !end.how.text.is_empty() {
                let (fail, _) = blame(&end.how.text);
                let body = Body::failure(&end.how.text, fail);
                self.errors.insert(format!("e{turn}"), body);
            }
            end
        });
        for one in &mut answer.items {
            // 记录里的第几次改乘二，中间空出来的给这里写的：记录里再改时还是比它新
            one.rev *= 2;
            if let Some(body) = self.errors.get(&one.item.id) {
                one.item.body = body.clone();
            }
            let known = self
                .live
                .iter()
                .position(|live| live.item.id == one.item.id);
            match (known, one.item.running()) {
                (Some(at), true) => self.live[at] = one.clone(),
                (Some(at), false) => drop(self.live.remove(at)),
                (None, true) => self.live.push(one.clone()),
                (None, false) => {}
            }
        }
        let Some(end) = ended.filter(|end| answer.open_turn && end.turn == Some(self.turn)) else {
            return answer;
        };
        for one in &self.live {
            let mut one = one.clone();
            one.rev += 1;
            (one.item.status, one.item.end) = (ItemStatus::Stopped, Some(end.at));
            answer.items.push(one);
        }
        let id = format!("e{}", self.turn);
        let mut stop = Stop::Interrupted;
        if let Some(body) = self.errors.get(&id).filter(|_| !end.how.text.is_empty()) {
            stop = blame(&end.how.text).1;
            answer.items.push(RecItem::new(Item {
                id,
                turn: self.turn,
                at: end.at,
                end: Some(end.at),
                status: ItemStatus::Done,
                body: body.clone(),
            }));
        }
        answer.items.push(RecItem::turn(self.turn, end.at, 0, stop));
        answer.open_turn = false;
        answer
    }
}
