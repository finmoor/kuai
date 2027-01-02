//! 记录里不写、画面上才看得到的：
//!
//! - 模型正说着时被打断、出了错：替它写上这一轮怎么停的。说了下一句以后记录里自己补上，编号一样；出错的原话只有
//!   画面上有，留着；
//! - 记录最后写着出错：在重试的画面上还转着，停在输入框上的就是不再重试了；
//! - 人在 `/tasks` 里停掉的后台命令：停在输入框上、下面没列着在跑的，就是都停了。

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fr_core::agent::{Body, Item, ItemStatus};
use fr_plugin::proto::{RecInfo, RecItem, Records, Stop};

use crate::records::blame;
use crate::view::Stopped;

/// 画面上没列着后台命令，过这么久还没有才算停了：可能正好画到一半
pub const BARE: Duration = Duration::from_secs(2);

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
    /// 画面停在输入框上
    idle: bool,
    /// 记录里最后写着出错
    failing: bool,
    /// 停在输入框上、下面没列着后台命令，是从什么时候起的（连同那时的毫秒数）
    bare: Option<(Instant, u64)>,
    /// 读到的会话信息：记录没再变的不带着它，停掉了后台命令也要报上去
    info: Option<RecInfo>,
    /// 记录里列着在跑的后台命令
    jobs: bool,
    /// 画面上已经没有了的后台命令
    gone: HashSet<String>,
}

/// 看了一眼画面以后，记录要不要重新读。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reread {
    No,
    Now,
    /// 过 [`BARE`] 再读
    Later,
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

    /// 看了一眼画面：写着怎么停的（`how`），停在输入框上（`idle`），输入框下面列着后台命令（`jobs`）。
    pub fn look(&mut self, how: Option<Stopped>, idle: bool, jobs: bool) -> Reread {
        // 出了错，不再重试了
        let over = idle && !self.idle && self.failing;
        self.idle = idle;
        let bare = idle && !jobs;
        let missed = bare && self.bare.is_none() && self.jobs;
        self.bare = bare.then(|| self.bare.unwrap_or_else(|| (Instant::now(), now_ms())));
        match self.halted(how) || over {
            true => Reread::Now,
            false if missed => Reread::Later,
            false => Reread::No,
        }
    }

    /// 画面上现在写着的停下。是新看到的回真。
    fn halted(&mut self, how: Option<Stopped>) -> bool {
        match how {
            Some(how) => {
                if (self.end.as_ref()).is_some_and(|end| end.shown && end.how == how) {
                    return false;
                }
                self.end = Some(End {
                    how,
                    at: now_ms(),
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

    /// 读到的 `answer` 里停了的后台命令去掉。
    fn clear(&mut self, answer: &mut Records, now: Instant) {
        let fresh = answer.info.is_some();
        if fresh {
            self.info = answer.info.take();
        }
        let Some(info) = self.info.as_mut() else {
            return;
        };
        let jobs = info.background.as_mut();
        let listed = jobs.as_ref().map_or(0, |jobs| jobs.len());
        // 那以后才起的不算：画面还没跟上
        let over = |since: Instant| now.saturating_duration_since(since) >= BARE;
        let bare = self.bare.filter(|(since, _)| over(*since));
        if let Some(jobs) = jobs {
            let old = (jobs.iter()).filter(|job| bare.is_some_and(|(_, bare)| job.at < bare));
            self.gone.extend(old.map(|job| job.id.clone()));
            jobs.retain(|job| !self.gone.contains(&job.id));
        }
        let left = info.background.as_ref().map_or(0, Vec::len);
        self.jobs = left > 0;
        if fresh || left < listed {
            answer.info = Some(info.clone());
        }
    }

    /// 往前翻出来的 `answer`：最后一轮怎么停的和它没关系，只补上出错的原话。
    pub fn older(&self, mut answer: Records) -> Records {
        answer.items.iter_mut().for_each(|one| self.blamed(one));
        answer
    }

    /// 画面上看到过出错原话的，换成原话。
    fn blamed(&self, one: &mut RecItem) {
        if let Some(body) = self.errors.get(&one.item.id) {
            one.item.body = body.clone();
        }
    }

    /// 读到的 `answer` 补上停下的那一轮。`seen` 是读之前看到的（[`Self::seen`]）；`failing`：记录最后写着出错，
    /// 会算怎么停的。
    pub fn fill(
        &mut self,
        mut answer: Records,
        seen: Option<End>,
        failing: Option<Stop>,
    ) -> Records {
        self.clear(&mut answer, Instant::now());
        self.failing = failing.is_some();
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
            self.blamed(one);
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
            if let Some(stop) = failing.filter(|_| answer.open_turn && self.idle) {
                close(&mut answer, self.turn, stop);
            }
            return answer;
        };
        for one in &self.live {
            let mut one = one.clone();
            one.rev += 1;
            (one.item.status, one.item.end) = (ItemStatus::Stopped, Some(end.at));
            answer.items.push(one);
        }
        let id = format!("e{}", self.turn);
        let mut stop = failing.unwrap_or(Stop::Interrupted);
        // 记录里写了出错的不再写一遍
        let error = self.errors.get(&id).filter(|_| failing.is_none());
        if let Some(body) = error.filter(|_| !end.how.text.is_empty()) {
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

fn now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as u64)
}

/// 第 `turn` 轮停在出错上。
pub fn close(answer: &mut Records, turn: u32, stop: Stop) {
    let at = answer.items.last().map_or(0, |one| one.item.at);
    answer.items.push(RecItem::turn(turn, at, 0, stop));
    answer.open_turn = false;
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::RecBackground;

    /// 在跑的后台命令：名字带 `+` 的是过一分钟才起的。
    fn listing(ids: &[&str]) -> Records {
        let job = |id: &&str| RecBackground {
            id: id.to_string(),
            at: match id.starts_with('+') {
                true => now_ms() + 60_000,
                false => 0,
            },
        };
        Records {
            info: Some(RecInfo {
                background: Some(ids.iter().map(job).collect()),
                ..RecInfo::default()
            }),
            ..Records::default()
        }
    }

    /// 这一回读到的里面还列着的。
    fn left(halts: &mut Halts, ids: &[&str], now: Instant) -> Vec<String> {
        let mut answer = listing(ids);
        halts.clear(&mut answer, now);
        let jobs = answer.info.and_then(|info| info.background);
        (jobs.into_iter().flatten()).map(|job| job.id).collect()
    }

    #[test]
    fn 画面上后台命令没了_过一会儿还没有才算停了_以后不再列() {
        let mut halts = Halts::default();
        let later = |halts: &Halts| halts.bare.unwrap().0 + BARE;
        assert_eq!(left(&mut halts, &["a"], Instant::now()), ["a"]);
        // 在干活的、还列着的不算
        assert_eq!(halts.look(None, false, false), Reread::No);
        assert_eq!(halts.look(None, true, true), Reread::No);
        // 没了：可能正好画到一半，等一等
        assert_eq!(halts.look(None, true, false), Reread::Later);
        assert_eq!(halts.look(None, true, false), Reread::No, "已经在等了");
        assert_eq!(left(&mut halts, &["a"], Instant::now()), ["a"]);
        assert_eq!(halts.look(None, true, true), Reread::No, "又画出来了");
        assert_eq!(halts.look(None, true, false), Reread::Later);
        let now = later(&halts);
        // 刚起的，画面还没跟上：不算
        assert_eq!(left(&mut halts, &["a", "+b"], now), ["+b"]);
        // 又起了一条：停掉的那条不跟着回来
        assert_eq!(halts.look(None, false, true), Reread::No);
        assert_eq!(left(&mut halts, &["a", "b"], Instant::now()), ["b"]);
    }

    #[test]
    fn 停掉后台命令时记录没再变_也报一次() {
        let mut halts = Halts::default();
        let unchanged = |halts: &mut Halts, now: Instant| {
            let mut answer = Records::default();
            halts.clear(&mut answer, now);
            answer.info.map(|info| info.background.unwrap().len())
        };
        assert_eq!(unchanged(&mut halts, Instant::now()), None, "还没读到过");
        assert_eq!(left(&mut halts, &["a"], Instant::now()), ["a"]);
        assert_eq!(unchanged(&mut halts, Instant::now()), None, "还在跑");
        assert_eq!(halts.look(None, true, false), Reread::Later);
        let now = halts.bare.unwrap().0 + BARE;
        assert_eq!(unchanged(&mut halts, now), Some(0));
        assert_eq!(unchanged(&mut halts, now), None, "报过了");
    }

    #[test]
    fn 打断以后往前翻_旧的那页不补停下() {
        let said = |turn: u32| {
            RecItem::new(Item {
                id: format!("{turn}"),
                turn,
                body: Body::User {
                    text: "说".into(),
                    images: Vec::new(),
                },
                ..Item::default()
            })
        };
        let open = |turn: u32| Records {
            open_turn: true,
            items: vec![said(turn)],
            ..Records::default()
        };
        let stopped = Stopped {
            text: String::new(),
            id: String::new(),
        };
        let mut halts = Halts::default();
        assert_eq!(halts.look(Some(stopped), true, false), Reread::Now);
        let answer = halts.fill(open(5), halts.seen(), None);
        assert_eq!(answer.items.last().unwrap().stop, Some(Stop::Interrupted));
        assert_eq!(halts.older(open(1)).items.len(), 1);
    }

    #[test]
    fn 记录最后是出错的_画面停在输入框上才算完() {
        let open = || Records {
            open_turn: true,
            items: vec![RecItem::new(Item {
                id: "1.e".into(),
                turn: 1,
                body: Body::error("出错"),
                ..Item::default()
            })],
            ..Records::default()
        };
        let mut halts = Halts::default();
        halts.look(None, false, false);
        let answer = halts.fill(open(), None, Some(Stop::Limit));
        assert!(answer.open_turn, "还在重试");
        assert_eq!(halts.look(None, true, false), Reread::Now);
        let answer = halts.fill(open(), None, Some(Stop::Limit));
        assert!(!answer.open_turn);
        assert_eq!(answer.items.last().unwrap().stop, Some(Stop::Limit));
        assert_eq!(halts.look(None, true, false), Reread::No, "说过了");
    }
}
