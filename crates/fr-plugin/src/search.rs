//! 在存着的对话里搜字（`sessions.search`），各家共用的几样：
//!
//! - [`Needle`]：先在原文里按字节找，找着了才解析。记录能有几个 GB，里面多半是工具的输出。
//! - [`newest_first`]：从最近的往前搜，几份一起，找够了、到时间了就停，回搜到了哪。
//! - [`hits`]：从读出来的条目里挑命中的。

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use aho_corasick::AhoCorasick;
use fr_core::agent::Item;
use fr_core::talk_search::{HITS, Hit, Role, Word, said};

use crate::proto::SearchAsk;

/// 最多几份一起搜
const THREADS: usize = 6;
/// 给 kuaid 的一条里，命中的字前后各留这么多字（它再截成一行）
const AROUND: usize = 300;

/// 要找的字，和它在 JSON 原文里的样子。
pub struct Needle {
    word: Word,
    /// 原文里有它才可能命中；None：说不准，都要解析了看
    raw: Option<AhoCorasick>,
}

impl Needle {
    pub fn new(query: &str) -> Option<Needle> {
        Needle::spelled(query, |raw| vec![raw.to_string()])
    }

    /// 同 [`Self::new`]，原文里写成 `\u91cd`、`\u003c`、`\/` 的也找得到（用 Go 写的程序把 `<`、`>`、`&` 写成
    /// 这样）。
    pub fn escaped(query: &str) -> Option<Needle> {
        Needle::spelled(query, |raw| {
            let mut all: Vec<String> = Vec::new();
            for how in 0..8 {
                let mut text = String::new();
                for one in raw.chars() {
                    // 同一个程序写同一类字只有一种写法
                    let coded = match one {
                        '<' | '>' | '&' | '\'' => how & 1 != 0,
                        '/' => how & 2 != 0,
                        one => how & 4 != 0 && !one.is_ascii(),
                    };
                    match one {
                        '/' if coded => text.push_str("\\/"),
                        one if coded => {
                            for unit in one.encode_utf16(&mut [0; 2]) {
                                text.push_str(&format!("\\u{unit:04x}"));
                            }
                        }
                        one => text.push(one),
                    }
                }
                if !all.contains(&text) {
                    all.push(text);
                }
            }
            all
        })
    }

    /// `spell`：在 JSON 原文里可能的几种写法。
    fn spelled(query: &str, spell: impl Fn(&str) -> Vec<String>) -> Option<Needle> {
        let query = query.trim();
        let word = Word::new(query)?;
        // 按字节找时只有 ASCII 分得清大小写：别的有大小写的字从那里断开，拿最长的一段去找
        let cased = |one: char| !one.is_ascii() && (one.is_lowercase() || one.is_uppercase());
        let part = (query.split(cased)).max_by_key(|part| part.len())?;
        let quoted = serde_json::to_string(part).ok()?;
        let raw = &quoted[1..quoted.len() - 1];
        let raw = (!raw.is_empty()).then(|| {
            AhoCorasick::builder()
                .ascii_case_insensitive(true)
                .build(spell(raw))
                .ok()
        });
        Some(Needle {
            word,
            raw: raw.flatten(),
        })
    }

    /// 这段原文里可能有。
    pub fn maybe(&self, raw: &[u8]) -> bool {
        self.raw.as_ref().is_none_or(|raw_of| raw_of.is_match(raw))
    }

    /// 这几个字里有。
    pub fn is_in(&self, text: &str) -> bool {
        self.word.is_in(text)
    }

    /// 一行一条 JSON 的记录里有没有一行算数。可能有的那几行才交给 `wanted` 解析了看。
    pub fn in_lines(&self, path: &Path, wanted: impl Fn(&[u8]) -> bool) -> bool {
        let Ok(file) = std::fs::File::open(path) else {
            return false;
        };
        let mut reader = std::io::BufReader::with_capacity(1 << 20, file);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => return false,
                Ok(_) if self.maybe(&line) && wanted(&line) => return true,
                Ok(_) => {}
            }
        }
    }

    /// 一句话、一段回答 → 命中的一条。
    pub fn hit(&self, item: &str, role: Role, text: &str) -> Option<Hit> {
        let (start, end) = self.word.marks(text).next()?;
        let back = text[..start].char_indices().rev().take(AROUND).last();
        let from = back.map_or(start, |(at, _)| at);
        let ahead = text[end..].char_indices().nth(AROUND);
        let to = ahead.map_or(text.len(), |(at, _)| end + at);
        Some(Hit {
            item: item.to_string(),
            role,
            text: text[from..to].to_string(),
        })
    }
}

/// 真实的路径，认两处是不是同一处（目录联接）。没有这一处的照原样。
pub fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 条目里命中的：只看用户说的、程序回答的。头 [`HITS`] 条，和后面还有几条。
pub fn hits<'a>(needle: &Needle, items: impl Iterator<Item = &'a Item>) -> (Vec<Hit>, usize) {
    let found = items.filter_map(|item| {
        let (role, text) = said(item)?;
        needle.hit(&item.id, role, text)
    });
    first(found)
}

/// 头 [`HITS`] 条，和后面还有几条。
pub fn first(mut found: impl Iterator<Item = Hit>) -> (Vec<Hit>, usize) {
    let hits: Vec<Hit> = found.by_ref().take(HITS).collect();
    (hits, found.count())
}

/// 从最近的往前搜。`list` 照 `at`（最近一次写的时刻）从新到旧排好；`each` 看一个，有命中的给出来；
/// `state` 给每个线程各造一份自己用的。回命中的，和 `until`（见 [`crate::proto::Searched`]）。
///
/// 找够 `limit` 个、过了 `ms` 就不再往下，手上的看完；同一时刻的要么都看了，要么都没看。
pub fn newest_first<T: Sync, H: Send, S>(
    list: &[T],
    at: impl Fn(&T) -> u64,
    ask: &SearchAsk,
    state: impl Fn() -> S + Sync,
    each: impl Fn(&mut S, &T) -> Option<H> + Sync,
) -> (Vec<H>, Option<u64>) {
    struct Going<H> {
        next: usize,
        /// 第几个、命中的
        found: Vec<(usize, H)>,
    }
    let since = Instant::now();
    let times: Vec<u64> = list.iter().map(at).collect();
    let start = match ask.before {
        Some(before) => times.partition_point(|at| *at >= before),
        None => 0,
    };
    let limit = ask.limit.max(1);
    let going = Mutex::new(Going {
        next: start,
        found: Vec::new(),
    });
    let take = |done: Option<(usize, H)>| -> Option<usize> {
        let mut going = going.lock().unwrap_or_else(|e| e.into_inner());
        going.found.extend(done);
        let next = going.next;
        // 停在两个不同的时刻中间
        let tied = next > start && times.get(next) == times.get(next - 1);
        let enough = going.found.len() >= limit || since.elapsed() >= Duration::from_millis(ask.ms);
        if next >= list.len() || (next > start && enough && !tied) {
            return None;
        }
        going.next += 1;
        Some(next)
    };
    let work = || {
        let mut state = state();
        let mut done = None;
        while let Some(at) = take(done.take()) {
            done = each(&mut state, &list[at]).map(|hit| (at, hit));
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, |cores| cores.get() / 2);
    let threads = threads.clamp(1, THREADS).min(list.len() - start);
    std::thread::scope(|scope| {
        for _ in 1..threads {
            scope.spawn(work);
        }
        work();
    });
    let mut going = going.into_inner().unwrap_or_else(|e| e.into_inner());
    going.found.sort_by_key(|(at, _)| *at);
    let until = (going.next < list.len()).then(|| times[going.next.max(1) - 1]);
    let found = going.found.into_iter().map(|(_, hit)| hit).collect();
    (found, until)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(limit: usize, before: Option<u64>, ms: u64) -> SearchAsk {
        SearchAsk {
            limit,
            before,
            ms,
            ..SearchAsk::default()
        }
    }

    #[test]
    fn 原文里先找一遍_转义_大小写() {
        let line = |text: &str| serde_json::to_vec(&serde_json::json!({ "t": text })).unwrap();
        let needle = Needle::new("Say \"HI\"").unwrap();
        assert!(needle.maybe(&line("say \"hi\" now")));
        assert!(!needle.maybe(&line("say hi")));
        // 有大小写、不是 ASCII 的字：从它断开找，不漏
        let needle = Needle::new("Ёлка run").unwrap();
        assert!(needle.maybe(&line("ёЛКА RUN")));
        assert!(needle.is_in("ёлка RUN"));
        assert!(Needle::new("ё").unwrap().maybe(&line("别的")));
        // 有的程序另有写法
        let raw = br#"{"t":"\u91CD\u8BD5 a \u003c b \ud83d\ude00 c\/d"}"#;
        for query in ["重试", "a < B", "😀", "C/D"] {
            assert!(!Needle::new(query).unwrap().maybe(raw), "{query}");
            assert!(Needle::escaped(query).unwrap().maybe(raw), "{query}");
            assert!(Needle::escaped(query).unwrap().maybe(&line(query)));
        }
        assert!(!Needle::escaped("重来").unwrap().maybe(raw));
        assert!(Needle::new(" ").is_none());
    }

    #[test]
    fn 命中的一条只留前后一段() {
        let needle = Needle::new("here").unwrap();
        let text = format!("{}HERE{}", "甲".repeat(400), "乙".repeat(400));
        let hit = needle.hit("i", Role::User, &text).unwrap();
        assert_eq!(hit.text.chars().count(), 604);
        assert!(needle.hit("i", Role::User, "没有").is_none());
        let many = (0..25).map(|n| Hit {
            item: n.to_string(),
            ..Hit::default()
        });
        let (hits, more) = first(many);
        assert_eq!((hits.len(), more), (20, 5));
    }

    #[test]
    fn 从新到旧_够了就停_同一时刻的不拆开() {
        let list: Vec<u64> = vec![90, 80, 70, 70, 70, 60, 50];
        let run = |ask: &SearchAsk, wanted: &(dyn Fn(u64) -> bool + Sync)| {
            newest_first(
                &list,
                |at| *at,
                ask,
                || (),
                |(), at| wanted(*at).then_some(*at),
            )
        };
        // 一个没找着也搜得完
        assert_eq!(run(&ask(5, None, 60_000), &|_| false), (vec![], None));
        // 够了就停：手上的几个也看完，停在两个时刻中间
        let (found, until) = run(&ask(1, None, 60_000), &|_| true);
        let until = until.unwrap();
        assert!(!found.is_empty() && found.iter().all(|at| *at >= until));
        assert_eq!(found.len(), list.iter().filter(|at| **at >= until).count());
        // 接着要，一个不漏、不重
        let mut all = found;
        let mut before = Some(until);
        while before.is_some() {
            let (found, until) = run(&ask(1, before, 60_000), &|_| true);
            all.extend(found);
            before = until;
        }
        assert_eq!(all, list);
        // 没时间了也至少看一个
        let (found, until) = run(&ask(9, Some(80), 0), &|_| true);
        assert!(found.len() >= 3 && until.is_none_or(|until| until <= 70));
        assert_eq!(run(&ask(9, Some(50), 0), &|_| true), (vec![], None));
    }
}
