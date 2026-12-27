//! 排着队的话：人在程序干活时说的，程序收下了、还没交给模型。记录里写着的照记录（[`fr_plugin::proto::RecInfo`]
//! 的 `queued`）；记录里不写的，照经对话交出去、对话里还没有的算。各端都照它显示：换了页面、换了一端也看得到。

use std::time::{Duration, Instant};

use fr_core::agent::{Body, Item, Queued, same_words};
use fr_plugin::proto::RecQueued;

/// 记录写着在排什么的，交出去这么久以后以它为准（人可能在终端里取回去改了）；程序停下这么久，队里就没有话了
const SETTLED: Duration = Duration::from_secs(3);

/// 经对话交出去的一句话。
struct Handed {
    id: String,
    text: String,
    images: usize,
    at: Instant,
    /// 交之前对话里最后一句用户的话的编号：前面可能说过一样的话，在它后面找
    after: String,
}

#[derive(Default)]
pub(super) struct Queue {
    handed: Vec<Handed>,
    count: u64,
    /// 从什么时候起没在干活
    rested: Option<Instant>,
    /// 程序停下时记录里还列着的（编号）：不会再轮到了
    stale: Vec<String>,
}

impl Queue {
    /// 干活时交出去了一句。
    pub fn hand(&mut self, text: &str, images: usize, after: String) {
        self.count += 1;
        self.handed.push(Handed {
            id: format!("sent-{}", self.count),
            text: text.to_string(),
            images,
            at: Instant::now(),
            after,
        });
    }

    /// 现在排着的。`busy`：在干活、在等人回答；`listed`：记录里写着在排的（没写是不知道），程序在 `started`
    /// 启动以前排的不算（上次没说完就退出了）。
    pub fn now(
        &mut self,
        busy: bool,
        items: &[Item],
        listed: Option<&[RecQueued]>,
        started: u64,
        now: Instant,
    ) -> Vec<Queued> {
        let since = |at: Instant| now.saturating_duration_since(at);
        match busy {
            true => self.rested = None,
            false if since(*self.rested.get_or_insert(now)) >= SETTLED => {
                self.handed.clear();
                self.stale = (listed.unwrap_or_default().iter())
                    .map(|one| one.id.clone())
                    .collect();
                return Vec::new();
            }
            false => {}
        }
        // 对话里有了的去掉。一样的话说了几遍的，一条对一条；挨着的几句也可能并成一条（Antigravity）
        let (mut from, mut at) = (0, 0);
        while let Some(one) = self.handed.get(at) {
            let last = items.iter().rposition(|item| item.id == one.after);
            let start = from.max(last.map_or(0, |at| at + 1));
            let rest = &self.handed[at..];
            let said = (items.iter().enumerate().skip(start)).find_map(|(nth, item)| {
                let Body::User { text, images } = &item.body else {
                    return None;
                };
                let count = (1..=rest.len()).find(|&count| {
                    let some = &rest[..count];
                    let texts: Vec<&str> = some.iter().map(|one| &*one.text).collect();
                    let shots: usize = some.iter().map(|one| one.images).sum();
                    same_words(text, &texts.join("\n"))
                        && (!text.trim().is_empty() || images.len() == shots)
                })?;
                Some((nth, count))
            });
            match said {
                Some((nth, count)) => {
                    self.handed.drain(at..at + count);
                    from = nth + 1;
                }
                None => at += 1,
            }
        }
        if listed.is_some() {
            self.handed.retain(|one| since(one.at) < SETTLED);
        }
        let mut out: Vec<Queued> = (listed.unwrap_or_default().iter())
            .filter(|one| one.at >= started && !self.stale.contains(&one.id))
            .map(|one| Queued {
                id: one.id.clone(),
                text: one.text.clone(),
                images: one.images,
            })
            .collect();
        // 记录里也列着的不列两遍
        let mut known: Vec<String> = out.iter().map(|one| one.text.clone()).collect();
        for one in &self.handed {
            match known.iter().position(|own| same_words(own, &one.text)) {
                Some(at) => {
                    known.swap_remove(at);
                }
                None => out.push(Queued {
                    id: one.id.clone(),
                    text: one.text.clone(),
                    images: one.images,
                }),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(id: &str, text: &str) -> Item {
        serde_json::from_value(serde_json::json!({
            "id": id, "turn": 1, "at": 5, "status": "done", "kind": "user", "text": text,
        }))
        .unwrap()
    }

    fn texts(queued: &[Queued]) -> Vec<&str> {
        queued.iter().map(|one| one.text.as_str()).collect()
    }

    #[test]
    fn 交出去的排着_对话里有了才去掉() {
        let mut queue = Queue::default();
        let now = Instant::now();
        let mut items = vec![said("u1", "继续")];
        queue.hand("继续", 0, "u1".into());
        queue.hand("继续", 0, "u1".into());
        queue.hand("看这张", 2, "u1".into());
        // 前面说过的一样的话不算
        let queued = queue.now(true, &items, None, 0, now);
        assert_eq!(texts(&queued), ["继续", "继续", "看这张"]);
        assert_eq!(queued[2].images, 2);
        // 等多久都排着
        let later = now + Duration::from_secs(600);
        assert_eq!(queue.now(true, &items, None, 0, later).len(), 3);
        // 一条对一条
        items.push(said("u2", "继续 "));
        assert_eq!(
            texts(&queue.now(true, &items, None, 0, later)),
            ["继续", "看这张"]
        );
        items.push(said("u3", "继续"));
        items.push(said("u4", "看这张"));
        assert!(queue.now(true, &items, None, 0, later).is_empty());
    }

    #[test]
    fn 几句并成一条交出去的_都不再排着() {
        let mut queue = Queue::default();
        let now = Instant::now();
        let mut items = vec![said("u1", "做慢的")];
        for text in ["甲", "乙", "丙\n丁", "戊"] {
            queue.hand(text, 0, "u1".into());
        }
        items.push(said("u2", "甲\n乙\n丙\n丁"));
        assert_eq!(texts(&queue.now(true, &items, None, 0, now)), ["戊"]);
    }

    #[test]
    fn 程序停下一阵就没有排着的() {
        let mut queue = Queue::default();
        let now = Instant::now();
        queue.hand("/compact", 0, String::new());
        assert_eq!(queue.now(false, &[], None, 0, now).len(), 1);
        // 只是两步之间停了一下
        assert_eq!(queue.now(true, &[], None, 0, now + SETTLED).len(), 1);
        assert_eq!(queue.now(false, &[], None, 0, now + SETTLED).len(), 1);
        let rest = now + SETTLED * 2;
        assert!(queue.now(false, &[], None, 0, rest).is_empty());
        assert!(queue.now(true, &[], None, 0, rest).is_empty());
    }

    #[test]
    fn 记录写着在排什么的_照记录() {
        let one = |id: &str, at: u64, text: &str| RecQueued {
            id: id.into(),
            at,
            text: text.into(),
            images: 0,
        };
        let mut queue = Queue::default();
        queue.hand("从对话发的", 0, String::new());
        let now = Instant::now();
        // 记录还没写到：先照交出去的
        let mut listed = vec![one("q1", 10, "上次没说完的"), one("q2", 90, "在终端里敲的")];
        assert_eq!(
            texts(&queue.now(true, &[], Some(&listed), 50, now)),
            ["在终端里敲的", "从对话发的"]
        );
        // 写到了：不列两遍
        listed.push(one("q3", 95, "从对话发的"));
        let queued = queue.now(true, &[], Some(&listed), 50, now);
        assert_eq!(texts(&queued), ["在终端里敲的", "从对话发的"]);
        assert_eq!(queued[1].id, "q3");
        // 人在终端里取回去了
        listed.pop();
        assert_eq!(
            texts(&queue.now(true, &[], Some(&listed), 50, now + SETTLED)),
            ["在终端里敲的"]
        );
        // 程序停下了还列着：以后接着干活也不再列
        let rest = now + SETTLED * 2;
        queue.now(false, &[], Some(&listed), 50, now + SETTLED);
        assert!(queue.now(false, &[], Some(&listed), 50, rest).is_empty());
        assert!(queue.now(true, &[], Some(&listed), 50, rest).is_empty());
        listed.push(one("q4", 99, "新的一句"));
        assert_eq!(
            texts(&queue.now(true, &[], Some(&listed), 50, rest)),
            ["新的一句"]
        );
    }
}
