//! 「在此对话中搜索」：查找栏里的字、一共几处、停在哪一处。三端共用。
//!
//! 手上的各条（[`State`]）在这里数；更早的、还没读到的问 `chat.find`，一页页往前，查完了才是总数。停的那一处
//! 还没读到时（[`TalkFind::reach`]），界面先把更早的对话读到那里，再滚过去。

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use fr_core::agent::State;
use fr_core::diff_find::count_text;
use fr_core::i18n::tr;
use fr_core::talk_search::{FindHit, Finds, Word, said};
use fr_core::tf;
use serde::Serialize;

/// 停在哪一处：哪一条里的第几处（从 0 起）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Spot {
    item: String,
    nth: usize,
}

/// 查找栏。没打开的不用建。
#[derive(Default)]
pub struct TalkFind {
    query: String,
    word: Option<Word>,
    /// 手上的各条各有几处，照先后；没有的不列
    here: Vec<(String, usize)>,
    /// 更早的
    older: Vec<(String, usize)>,
    /// 数过的：字的摘要、几处。字没变的不重数
    counted: HashMap<String, (u64, usize)>,
    /// 更早的查到第几条了：下一次问的 `before`；0 是查完了、前面没有了
    rest: usize,
    /// 手上的从第几条起、那一条是哪条：变了，看是往前读了一些，还是整份换过
    head: (usize, String),
    /// 更早的又问到一段：和手上的重着的要去掉
    joined: bool,
    /// 正在问的是第几次问、问的第几条以前的；没在问是 None
    asking: Option<(u32, usize)>,
    asked: u32,
    failed: String,
    spot: Option<Spot>,
    /// 从搜索结果来的：停在这一条
    want: Option<String>,
    /// 还没停过：等有了命中的再停
    fresh: bool,
    turn: u32,
}

/// 查找栏上画的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct FindLook {
    pub query: String,
    /// 「3 / 6」「没有匹配的内容」；没输入字、还没查完又没有的是空的
    pub count: String,
    /// 更早的还在查
    pub busy: bool,
    /// 更早的没查成的原因
    pub failed: String,
    /// 有没有上一处、下一处
    pub any: bool,
    /// 停的那一处在哪一条（空的没有）、是那一条里的第几处（从 0 起）、那一条一共几处
    pub item: String,
    pub nth: u32,
    pub of: u32,
    /// 停的那一处还没读到：先读更早的
    pub reach: bool,
    /// 每停一次加一：同一处再停一次也滚过去
    pub turn: u32,
}

/// 要去问的一段更早的：`query`、`before` 带给 `chat.find`（另加指哪个对话的 `id` 或 `ref`），`turn` 连同
/// 结果交回来。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FindNext {
    pub turn: u32,
    pub query: String,
    pub before: usize,
}

/// 停着的那一处画在哪（[`drawn`]）：第几段字里的第几处，都从 0 起。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct FindSpot {
    pub text: u32,
    pub nth: u32,
}

/// 停着的那一处画在哪：`texts` 是那一条画出来的各段字。Markdown 的记号、网址不画，画出来的可能比原文里少，
/// 按先后折算过去。一处都没画的是 None。
pub fn drawn(look: &FindLook, texts: &[String]) -> Option<FindSpot> {
    let word = Word::new(&look.query)?;
    let counts: Vec<usize> = (texts.iter())
        .map(|text| word.marks(text).count())
        .collect();
    let count: usize = counts.iter().sum();
    let (nth, of) = (look.nth as usize, look.of as usize);
    let mut nth = match of == count {
        true => nth,
        false => (nth * count / of.max(1)).min(count.checked_sub(1)?),
    };
    for (text, count) in counts.into_iter().enumerate() {
        if nth < count {
            return Some(FindSpot {
                text: text as u32,
                nth: nth as u32,
            });
        }
        nth -= count;
    }
    None
}

/// `text` 里的各处 `marks`（从哪个字节到哪个字节）换成 UTF-16 的位置，一对一对排：网页、安卓的字符串这样数。
pub fn utf16(text: &str, marks: Vec<(usize, usize)>) -> Vec<u32> {
    let mut at = (0, 0);
    let mut unit = |byte: usize| {
        at.1 += text[at.0..byte].encode_utf16().count() as u32;
        at.0 = byte;
        at.1
    };
    (marks.into_iter())
        .flat_map(|(start, end)| [unit(start), unit(end)])
        .collect()
}

impl TalkFind {
    /// 从搜索结果来的：搜 `query`，停在 `item` 那一条。
    pub fn at(query: &str, item: &str) -> TalkFind {
        let mut find = TalkFind::default();
        find.set(query);
        find.want = (!item.is_empty()).then(|| item.to_string());
        find
    }

    /// 改了要找的字。之后调 [`TalkFind::sync`]。
    pub fn set(&mut self, query: &str) {
        if query == self.query {
            return;
        }
        let word = Word::new(query);
        *self = TalkFind {
            query: query.to_string(),
            fresh: word.is_some(),
            word,
            turn: self.turn,
            asked: self.asked,
            ..TalkFind::default()
        };
    }

    /// 对话变了、改了字：重新数手上的。`from` 是视野里头一条，头一次停在它这里或者它后面。
    pub fn sync(&mut self, chat: &State, from: &str) {
        let Some(word) = &self.word else {
            return;
        };
        let mut here = Vec::new();
        for item in &chat.items {
            let Some((_, text)) = said(item) else {
                continue;
            };
            let mut hasher = DefaultHasher::new();
            text.hash(&mut hasher);
            let mark = hasher.finish();
            let count = match self.counted.get(&item.id) {
                Some((same, count)) if *same == mark => *count,
                _ => {
                    let count = word.marks(text).count();
                    self.counted.insert(item.id.clone(), (mark, count));
                    count
                }
            };
            if count > 0 {
                here.push((item.id.clone(), count));
            }
        }
        self.here = here;
        let first = chat.items.first().map_or("", |item| item.id.as_str());
        let moved = (chat.first, first) != (self.head.0, self.head.1.as_str());
        if moved || self.joined {
            let known: HashSet<&str> = chat.items.iter().map(|item| item.id.as_str()).collect();
            // 往前读了一些：原来的头一条还在。不是的话整份换过，更早的重新查
            let grown = chat.first <= self.head.0 && known.contains(self.head.1.as_str());
            match grown {
                true => {
                    self.older
                        .retain(|(item, _)| !known.contains(item.as_str()));
                    self.rest = self.rest.min(chat.first);
                }
                false => {
                    // 读过、又不在手上的：走到那里要重新读
                    self.counted.retain(|id, _| known.contains(id.as_str()));
                    self.older.clear();
                    self.rest = chat.first;
                    self.asking = None;
                    self.failed.clear();
                }
            }
            self.head = (chat.first, first.to_string());
            self.joined = false;
        }
        self.settle(chat, from);
    }

    /// 停着的那一处还在不在；还没停过的停一次。
    fn settle(&mut self, chat: &State, from: &str) {
        if let Some(want) = &self.want {
            // 读到头也没有这一条：照平常的停
            if chat.first > 0 || chat.items.iter().any(|item| item.id == *want) {
                if self.spot.as_ref().is_none_or(|spot| spot.item != *want) {
                    self.stop(want.clone(), 0);
                }
                return;
            }
            self.want = None;
            self.spot = None;
            self.fresh = true;
        }
        if let Some(spot) = &mut self.spot {
            let of = (self.older.iter().chain(&self.here)).find(|(item, _)| *item == spot.item);
            match of {
                Some((_, count)) => spot.nth = spot.nth.min(count - 1),
                // 那一条没了（换了对话）、改得没有了
                None => self.spot = None,
            }
            return;
        }
        if !self.fresh {
            return;
        }
        let place = |id: &str| chat.items.iter().position(|item| item.id == id);
        let from = place(from).unwrap_or(0);
        let after = (self.here.iter()).find(|(item, _)| place(item).is_some_and(|at| at >= from));
        let next = match after {
            Some((item, _)) => Some((item.clone(), 0)),
            // 后面没有：最近的前一处。手上的没有，等更早的查到
            None => (self.here.last().or(self.older.last()))
                .map(|(item, count)| (item.clone(), count - 1)),
        };
        if let Some((item, nth)) = next {
            self.stop(item, nth);
        }
    }

    fn stop(&mut self, item: String, nth: usize) {
        self.spot = Some(Spot { item, nth });
        self.fresh = false;
        self.turn += 1;
    }

    /// 更早的还没查完：去问的下一页。
    pub fn next(&mut self) -> Option<FindNext> {
        if self.word.is_none() || self.rest == 0 || self.asking.is_some() || !self.failed.is_empty()
        {
            return None;
        }
        self.asked += 1;
        self.asking = Some((self.asked, self.rest));
        Some(FindNext {
            turn: self.asked,
            query: self.query.clone(),
            before: self.rest,
        })
    }

    /// 问到了。字改过、整份换过以后才到的不要。之后调 [`TalkFind::sync`]。
    pub fn came(&mut self, turn: u32, found: Finds) {
        let Some((_, before)) = self.asking.take_if(|(asked, _)| *asked == turn) else {
            return;
        };
        self.joined = true;
        let mut older: Vec<(String, usize)> = (found.hits.into_iter())
            .filter(|hit| hit.count > 0)
            .map(|FindHit { item, count }| (item, count))
            .collect();
        older.append(&mut self.older);
        self.older = older;
        // 往前没有挪动的当查完了，不来回问。问的时候手上往前读得更远了的照手上的
        self.rest = match found.first < before {
            true => self.rest.min(found.first),
            false => 0,
        };
    }

    /// 没问成。
    pub fn broke(&mut self, turn: u32, why: &str) {
        if self.asking.take_if(|(asked, _)| *asked == turn).is_some() {
            self.failed = tf!("无法搜索更早的对话：{err}", err = why);
        }
    }

    /// 「重试」。
    pub fn again(&mut self) {
        self.failed.clear();
    }

    /// 往后（`by` 是 1）、往前（-1）挪一处，到头了从另一头接着。
    pub fn step(&mut self, by: i32) {
        self.want = None;
        let all: Vec<&(String, usize)> = self.older.iter().chain(&self.here).collect();
        let total: usize = all.iter().map(|(_, count)| count).sum();
        if total == 0 {
            return;
        }
        let now = self.place().unwrap_or(match by > 0 {
            true => total - 1,
            false => 0,
        });
        let mut next = match by > 0 {
            true => (now + 1) % total,
            false => (now + total - 1) % total,
        };
        for (item, count) in all {
            if next < *count {
                let item = item.clone();
                return self.stop(item, next);
            }
            next -= count;
        }
    }

    /// 停着的是全部里的第几处（从 0 起）。
    fn place(&self) -> Option<usize> {
        let spot = self.spot.as_ref()?;
        let mut before = 0;
        for (item, count) in self.older.iter().chain(&self.here) {
            if *item == spot.item {
                return Some(before + spot.nth);
            }
            before += count;
        }
        None
    }

    /// 停的那一处还没读到：界面读更早的对话，读到为止。
    pub fn reach(&self) -> bool {
        let Some(spot) = &self.spot else {
            return false;
        };
        self.head.0 > 0
            && !self.counted.contains_key(&spot.item)
            && !self.here.iter().any(|(item, _)| *item == spot.item)
    }

    /// `text` 里的各处，从哪个字节到哪个字节。
    pub fn marks(&self, text: &str) -> Vec<(usize, usize)> {
        (self.word.iter())
            .flat_map(|word| word.marks(text))
            .collect()
    }

    /// 手上有命中的各条：在它们里面标。
    pub fn items(&self) -> Vec<String> {
        self.here.iter().map(|(item, _)| item.clone()).collect()
    }

    pub fn look(&self) -> FindLook {
        let total: usize = (self.older.iter().chain(&self.here))
            .map(|(_, count)| count)
            .sum();
        let busy = self.word.is_some() && self.rest > 0 && self.failed.is_empty();
        let of = |item: &str| {
            (self.older.iter().chain(&self.here))
                .find(|(one, _)| one == item)
                .map_or(0, |(_, count)| *count)
        };
        let spot = self.spot.as_ref();
        FindLook {
            query: self.query.clone(),
            count: match busy && total == 0 {
                true => String::new(),
                false => count_text(total, self.place(), self.word.is_some()),
            },
            busy,
            failed: self.failed.clone(),
            any: total > 0,
            item: spot.map(|spot| spot.item.clone()).unwrap_or_default(),
            nth: spot.map_or(0, |spot| spot.nth as u32),
            of: spot.map_or(0, |spot| of(&spot.item) as u32),
            reach: self.reach(),
            turn: self.turn,
        }
    }

    /// 输入框里的占位字。
    pub fn hint() -> &'static str {
        tr("在此对话中搜索")
    }
}

#[cfg(test)]
mod tests {
    use fr_core::agent::{Body, Item};

    use super::*;

    fn item(id: &str, text: &str) -> Item {
        Item {
            id: id.into(),
            body: Body::Assistant { text: text.into() },
            ..Item::default()
        }
    }

    fn state(first: usize, items: &[(&str, &str)]) -> State {
        State {
            first,
            items: items.iter().map(|(id, text)| item(id, text)).collect(),
            ..State::default()
        }
    }

    fn finds(first: usize, hits: &[(&str, usize)]) -> Finds {
        Finds {
            hits: (hits.iter())
                .map(|(item, count)| FindHit {
                    item: item.to_string(),
                    count: *count,
                })
                .collect(),
            first,
        }
    }

    fn shown(find: &TalkFind) -> String {
        let look = find.look();
        format!("{} {}#{}", look.count, look.item, look.nth)
    }

    #[test]
    fn 停的那一处画在哪_记号里的不画_按先后折算() {
        let look = |nth: u32, of: u32| FindLook {
            query: "重试".into(),
            nth,
            of,
            ..FindLook::default()
        };
        let at = |look: FindLook, texts: &[&str]| {
            let texts: Vec<String> = texts.iter().map(|text| text.to_string()).collect();
            drawn(&look, &texts).map(|spot| (spot.text, spot.nth))
        };
        // 都画出来了：数过去
        let texts = ["重试", "没有", "先重试，再重试"];
        assert_eq!(at(look(0, 3), &texts), Some((0, 0)));
        assert_eq!(at(look(1, 3), &texts), Some((2, 0)));
        assert_eq!(at(look(2, 3), &texts), Some((2, 1)));
        // 原文里六处、画出来三处
        assert_eq!(at(look(5, 6), &texts), Some((2, 1)));
        assert_eq!(at(look(2, 6), &texts), Some((2, 0)));
        // 画出来的反而多：不会数过头
        assert_eq!(at(look(1, 2), &texts), Some((2, 0)));
        assert_eq!(at(look(0, 1), &["没有"]), None);
        assert_eq!(at(FindLook::default(), &texts), None);
    }

    #[test]
    fn 各处换成_utf16_的位置() {
        let text = "🙂先重试，再重试";
        let marks = Word::new("重试").unwrap().marks(text).collect();
        assert_eq!(utf16(text, marks), [3, 5, 7, 9]);
    }

    #[test]
    fn 从视野里头一条往后停_一处处走_到头接着另一头() {
        let chat = state(
            0,
            &[
                ("a", "重试"),
                ("b", "没有"),
                ("c", "重试，再重试"),
                ("d", ""),
            ],
        );
        let mut find = TalkFind::default();
        find.set("重试");
        find.sync(&chat, "b");
        assert_eq!(shown(&find), "2 / 3 c#0");
        assert_eq!(find.next(), None, "前面没有了");
        for expected in ["3 / 3 c#1", "1 / 3 a#0"] {
            find.step(1);
            assert_eq!(shown(&find), expected);
        }
        find.step(-1);
        assert_eq!(shown(&find), "3 / 3 c#1");
        assert_eq!(find.items(), ["a", "c"]);
        // 后面没有：停在前面最近的一处
        find.set("没有");
        find.sync(&chat, "c");
        assert_eq!(shown(&find), "1 / 1 b#0");
        find.set("别的");
        find.sync(&chat, "c");
        assert_eq!(shown(&find), "没有匹配的内容 #0");
        assert!(!find.look().any);
        find.step(1);
        find.set(" ");
        find.sync(&chat, "c");
        assert_eq!(shown(&find), " #0");
    }

    #[test]
    fn 说着话_停的不动_数目跟着变() {
        let mut chat = state(0, &[("a", "重试"), ("b", "重试")]);
        let mut find = TalkFind::default();
        find.set("重试");
        find.sync(&chat, "b");
        let turn = find.look().turn;
        chat.items.push(item("c", "重试重试"));
        find.sync(&chat, "b");
        assert_eq!(shown(&find), "2 / 4 b#0");
        assert_eq!(find.look().turn, turn, "不滚");
        // 停的那一条改得没有了
        chat.items[1] = item("b", "好了");
        find.sync(&chat, "b");
        assert_eq!(shown(&find), "3 处 #0");
        find.step(1);
        assert_eq!(shown(&find), "1 / 3 a#0");
    }

    #[test]
    fn 整份换过_读过的几条不在手上了_走到那里重新读() {
        let mut find = TalkFind::default();
        find.set("重试");
        find.sync(
            &state(0, &[("a", "重试"), ("b", "重试"), ("c", "重试")]),
            "c",
        );
        // 断线重连：只剩最后一页
        let chat = state(2, &[("c", "重试")]);
        find.sync(&chat, "c");
        let ask = find.next().unwrap();
        find.came(ask.turn, finds(0, &[("a", 1), ("b", 1)]));
        find.sync(&chat, "c");
        find.step(-1);
        assert_eq!(shown(&find), "2 / 3 b#0");
        assert!(find.look().reach);
    }

    #[test]
    fn 更早的一页页查_停到没读到的先去读() {
        let chat = state(600, &[("x", "没有"), ("y", "重试")]);
        let mut find = TalkFind::default();
        find.set("重试");
        find.sync(&chat, "x");
        assert_eq!(shown(&find), "1 / 1 y#0");
        assert!(find.look().busy);
        let ask = find.next().unwrap();
        assert_eq!(ask.before, 600);
        assert_eq!(find.next(), None, "正在问");
        find.came(ask.turn, finds(100, &[("m", 2), ("n", 1)]));
        find.sync(&chat, "x");
        assert_eq!(shown(&find), "4 / 4 y#0");
        find.step(-1);
        assert_eq!(shown(&find), "3 / 4 n#0");
        assert!(find.look().reach, "还没读到");
        // 往前读了一页：`n` 到手上了，没查过的那几条不用再问
        let chat = state(
            50,
            &[
                ("l", "重试"),
                ("m", "重试重试"),
                ("n", "重试"),
                ("x", ""),
                ("y", "重试"),
            ],
        );
        find.sync(&chat, "x");
        assert_eq!(shown(&find), "4 / 5 n#0");
        assert!(!find.look().reach);
        let ask = find.next().unwrap();
        assert_eq!(ask.before, 50);
        find.came(ask.turn, finds(0, &[]));
        find.sync(&chat, "x");
        assert!(!find.look().busy);
        assert_eq!(find.next(), None);
    }

    #[test]
    fn 手上的没有_等更早的查到再停() {
        let chat = state(600, &[("x", "没有")]);
        let mut find = TalkFind::default();
        find.set("重试");
        find.sync(&chat, "x");
        assert_eq!(shown(&find), " #0", "还没查完，不说没有");
        let ask = find.next().unwrap();
        find.came(ask.turn, finds(300, &[("m", 2)]));
        find.sync(&chat, "x");
        assert_eq!(shown(&find), "2 / 2 m#1", "离得最近的");
        // 没问成：说原因，重试从那里接着
        let ask = find.next().unwrap();
        find.broke(ask.turn, "超时");
        let look = find.look();
        assert_eq!(look.failed, "无法搜索更早的对话：超时");
        assert!(!look.busy);
        assert_eq!(find.next(), None);
        find.again();
        assert_eq!(find.next().unwrap().before, 300);
    }

    #[test]
    fn 从搜索结果来的停在那一条_没有那一条照平常的停() {
        let chat = state(600, &[("x", "重试"), ("y", "重试")]);
        let mut find = TalkFind::at("重试", "m");
        find.sync(&chat, "x");
        assert!(find.look().reach);
        assert_eq!(find.look().item, "m");
        // 读到了：那一条在搜的时候有、现在没有这几个字也停在那里
        let chat = state(500, &[("m", "好"), ("x", "重试"), ("y", "重试")]);
        find.sync(&chat, "x");
        let look = find.look();
        assert_eq!((look.item.as_str(), look.reach, look.of), ("m", false, 0));
        assert_eq!(look.count, "2 处");
        find.step(1);
        assert_eq!(find.look().item, "x");
        // 读到头也没有
        let mut find = TalkFind::at("重试", "没有这条");
        let chat = state(0, &[("x", "重试"), ("y", "重试")]);
        find.sync(&chat, "y");
        assert_eq!(shown(&find), "2 / 2 y#0");
    }

    #[test]
    fn 改了字_换了对话_晚到的不要() {
        let chat = state(600, &[("x", "重试")]);
        let mut find = TalkFind::default();
        find.set("重试");
        find.sync(&chat, "x");
        let old = find.next().unwrap();
        find.set("别的");
        find.sync(&chat, "x");
        find.came(old.turn, finds(0, &[("m", 9)]));
        find.sync(&chat, "x");
        assert_eq!(shown(&find), " #0");
        let ask = find.next().unwrap();
        // 整份重来（重连）：更早的重新查
        let chat = state(900, &[("p", "别的")]);
        find.sync(&chat, "p");
        find.came(ask.turn, finds(300, &[("m", 9)]));
        find.sync(&chat, "p");
        assert_eq!(shown(&find), "1 / 1 p#0");
        assert_eq!(find.next().unwrap().before, 900);
    }
}
