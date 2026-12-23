//! 插件的日志（`plugin.log`）：和它收发的每一行、它写到标准错误输出的、kuaid 对它做了什么，留最近的一段。
//!
//! 一个插件一份，在内存里：插件重起了接着记，kuaid 停了就没了。密码、令牌遮掉，见 [`super::mask`]；心跳不记。

use std::borrow::Cow;
use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, Read, Write};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use aho_corasick::AhoCorasick;
use fr_core::i18n::either;
use fr_core::plugins::{Log, LogAsk, LogKind, LogLine};

use super::mask::Masks;
use super::running::both;
use fr_plugin::rpc::RpcError;

/// 留多少，都是字节。
struct Room {
    /// 一行
    line: usize,
    /// 一共
    all: usize,
}

const USUAL: Room = Room {
    line: 8 << 10,
    all: 512 << 10,
};
/// 开发模式的：整行留着，写插件的人拿它当测试的数据
const DEV: Room = Room {
    line: 4 << 20,
    all: 8 << 20,
};
/// 一行比留下的多收这么多再找密码：断在密码中间的认不出来
const EXTRA: usize = 64 << 10;
/// 没说一条最多多少的，给这么多
const SHOWN: usize = 4 << 10;
/// 一条另算这么多：很短的也占地方
const EACH: usize = 100;

/// 看一眼就知道要不要细看的几个方法名
static WATCHED: LazyLock<AhoCorasick> = LazyLock::new(|| {
    AhoCorasick::new(["host.keep.set", "secret.get", "\"ping\"", "\"pong\""]).expect("写死的几段字")
});

struct Entry {
    line: LogLine,
    /// kuaid 说的，英文的
    english: String,
}

#[derive(Default)]
struct Kept {
    lines: VecDeque<Entry>,
    size: usize,
    /// 上一条的编号
    last: u64,
}

/// 一个插件留着的那一段。
#[derive(Default)]
pub struct Journal {
    kept: Mutex<Kept>,
    more: Condvar,
}

impl Journal {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn push(&self, kind: LogKind, text: String, english: String, size: usize, room: &Room) {
        let mut kept = self.kept();
        kept.last += 1;
        let line = LogLine {
            seq: kept.last,
            at: fr_core::store::now_ms(),
            kind,
            size: if size > text.len() { size as u64 } else { 0 },
            text,
        };
        kept.size += line.text.len() + EACH;
        kept.lines.push_back(Entry { line, english });
        while kept.size > room.all && kept.lines.len() > 1 {
            let old = kept.lines.pop_front();
            kept.size -= old.map_or(0, |old| old.line.text.len() + EACH);
        }
        drop(kept);
        self.more.notify_all();
    }

    /// kuaid 记的一句错，两种语言各一份。
    pub fn told(&self, error: &RpcError) {
        let english = error.data["en"].as_str().unwrap_or_default().to_string();
        let size = error.message.len();
        self.push(LogKind::Kuai, error.message.clone(), english, size, &USUAL);
    }

    /// 都扔掉：插件卸载了。
    pub fn clear(&self) {
        let mut kept = self.kept();
        kept.lines.clear();
        kept.size = 0;
    }

    /// 编号在 `after` 以后的，照 `ask` 留最近几条、截断。
    pub fn read(&self, ask: &LogAsk, after: u64) -> Log {
        let kept = self.kept();
        let new = kept.lines.iter().filter(|one| one.line.seq > after);
        let skip = match ask.limit {
            0 => 0,
            limit => new.clone().count().saturating_sub(limit),
        };
        let most = if ask.cut == 0 { SHOWN } else { ask.cut };
        Log {
            lines: new.skip(skip).map(|one| one.shown(most)).collect(),
        }
    }

    /// 等到有编号在 `after` 以后的，最多等 `wait`。
    pub fn wait(&self, after: u64, wait: Duration) {
        let kept = self.kept();
        drop(
            self.more
                .wait_timeout_while(kept, wait, |kept| kept.last <= after),
        );
    }
}

impl Entry {
    fn shown(&self, most: usize) -> LogLine {
        let text = match self.english.is_empty() {
            true => self.line.text.as_str(),
            false => either(&self.line.text, &self.english, ""),
        };
        let cut = &text[..text.floor_char_boundary(most)];
        LogLine {
            size: match self.line.size {
                0 if cut.len() < text.len() => text.len() as u64,
                size => size,
            },
            text: cut.to_string(),
            ..self.line.clone()
        }
    }
}

/// 一次起来的插件往 [`Journal`] 里记的那一头。
#[derive(Clone)]
pub struct Trace {
    journal: Arc<Journal>,
    masks: Masks,
    /// 问了 `secret.get`、还没答的
    asked: Arc<Mutex<HashSet<u64>>>,
    /// 开发模式的
    pub dev: bool,
}

impl Trace {
    pub fn new(journal: Arc<Journal>, masks: Masks, dev: bool) -> Trace {
        Trace {
            journal,
            masks,
            asked: Arc::default(),
            dev,
        }
    }

    fn room(&self) -> &'static Room {
        if self.dev { &DEV } else { &USUAL }
    }

    /// kuaid 说的一句，两种语言各记一份。
    pub fn note(&self, words: impl Fn() -> String) {
        self.journal.told(&both(|| self.masks.text(&words())));
    }

    /// 记一行（`line` 不带换行）；`size` 是整行多长，比 `line` 长的是没收全。
    pub fn line(&self, kind: LogKind, line: &[u8], size: usize) {
        let whole = line.len() >= size;
        let Some(line) = self.careful(kind, line, whole) else {
            return;
        };
        let text = self.masks.bytes(&line);
        let mut text = String::from_utf8_lossy(&text);
        if kind == LogKind::Stderr {
            // 各端直接显示：颜色转义、控制字符去掉。收发的是 JSON，里面本来就没有
            text = (crate::models::strip_ansi(&text).chars())
                .filter(|c| !c.is_control() || *c == '\t')
                .collect::<String>()
                .into();
        }
        let room = self.room();
        let kept = text[..text.floor_char_boundary(room.line)].to_string();
        // 遮掉以后短了的不是截断
        let size = if whole { text.len() } else { size };
        self.journal.push(kind, kept, String::new(), size, room);
    }

    /// 密码第一次出现的那几种先记下来要遮什么；不用记的是 None。
    fn careful<'a>(&self, kind: LogKind, line: &'a [u8], whole: bool) -> Option<Cow<'a, [u8]>> {
        if !matches!(kind, LogKind::Sent | LogKind::Received) {
            return Some(Cow::Borrowed(line));
        }
        let mut asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        let waiting = kind == LogKind::Received && !asked.is_empty();
        if !waiting && !WATCHED.is_match(line) {
            return Some(Cow::Borrowed(line));
        }
        let Ok(message) = serde_json::from_slice::<serde_json::Value>(line) else {
            // 没收全、里面可能有密码的：不留内容
            return Some(match whole {
                true => Cow::Borrowed(line),
                false => Cow::Borrowed(b"***"),
            });
        };
        let id = message["id"].as_u64();
        match (kind, message["method"].as_str(), id) {
            (_, Some("ping" | "pong"), None) => return None,
            // 插件交来存的保密值
            (LogKind::Received, Some("host.keep.set"), _) => {
                if let Some(secret) = message["params"]["value"].as_str() {
                    self.masks.add(secret);
                }
            }
            (LogKind::Sent, Some("secret.get"), Some(id)) => {
                asked.insert(id);
            }
            // 密钥来源答的密码
            (LogKind::Received, None, Some(id)) if asked.remove(&id) => {
                self.hide(&message["result"]);
            }
            _ => {}
        }
        Some(Cow::Borrowed(line))
    }

    /// `answer` 里的字、数都遮掉：插件写错了键的也算。
    fn hide(&self, answer: &serde_json::Value) {
        match answer {
            serde_json::Value::String(text) => self.masks.add(text),
            serde_json::Value::Number(number) => self.masks.add(&number.to_string()),
            serde_json::Value::Array(all) => all.iter().for_each(|one| self.hide(one)),
            serde_json::Value::Object(all) => all.values().for_each(|one| self.hide(one)),
            _ => {}
        }
    }
}

/// 一段段来的凑成整行记下来。
struct Feed {
    trace: Trace,
    kind: LogKind,
    /// 这一行的开头，比 [`Room::line`] 多收 [`EXTRA`]
    head: Vec<u8>,
    /// 这一行已经来了多长
    size: usize,
}

impl Feed {
    fn new(trace: Trace, kind: LogKind) -> Feed {
        Feed {
            trace,
            kind,
            head: Vec::new(),
            size: 0,
        }
    }

    fn take(&mut self, mut bytes: &[u8]) {
        let most = self.trace.room().line + EXTRA;
        loop {
            let end = bytes.iter().position(|byte| *byte == b'\n');
            let part = &bytes[..end.unwrap_or(bytes.len())];
            let room = most - self.head.len();
            self.head.extend_from_slice(&part[..part.len().min(room)]);
            self.size += part.len();
            let Some(end) = end else {
                return;
            };
            self.trace.line(self.kind, &self.head, self.size);
            self.head.clear();
            // 偶尔一行很长的，不一直占着
            self.head.shrink_to(EXTRA);
            self.size = 0;
            bytes = &bytes[end + 1..];
        }
    }
}

/// 发给插件的那一头：写过去的同时记下来。
pub struct Sent<W> {
    out: W,
    feed: Feed,
}

impl<W: Write> Sent<W> {
    pub fn new(out: W, trace: Trace) -> Sent<W> {
        Sent {
            out,
            feed: Feed::new(trace, LogKind::Sent),
        }
    }
}

impl<W: Write> Write for Sent<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = self.out.write(bytes)?;
        self.feed.take(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// 插件发来的那一头：读到的同时记下来。
pub struct Seen<R> {
    input: R,
    feed: Feed,
}

impl<R: BufRead> Seen<R> {
    pub fn new(input: R, trace: Trace) -> Seen<R> {
        Seen {
            input,
            feed: Feed::new(trace, LogKind::Received),
        }
    }
}

impl<R: BufRead> Read for Seen<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let ready = self.fill_buf()?;
        let count = ready.len().min(out.len());
        out[..count].copy_from_slice(&ready[..count]);
        self.consume(count);
        Ok(count)
    }
}

impl<R: BufRead> BufRead for Seen<R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        self.input.fill_buf()
    }

    fn consume(&mut self, count: usize) {
        // 已经在缓冲里的，再要一次不会去读
        if let Ok(ready) = self.input.fill_buf() {
            self.feed.take(&ready[..count.min(ready.len())]);
        }
        self.input.consume(count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(dev: bool) -> (Arc<Journal>, Masks, Trace) {
        let (journal, masks) = (Arc::<Journal>::default(), Masks::default());
        let trace = Trace::new(journal.clone(), masks.clone(), dev);
        (journal, masks, trace)
    }

    /// 留着的各条：记号、内容。
    fn all(journal: &Journal) -> Vec<String> {
        let ask = LogAsk {
            cut: usize::MAX,
            ..LogAsk::default()
        };
        (journal.read(&ask, 0).lines.iter())
            .map(|line| format!("{} {}", line.kind.mark(), line.text))
            .collect()
    }

    #[test]
    fn 收发的每一行都记下来_带方向_密码遮掉() {
        let (journal, masks, trace) = trace(false);
        let mut sent = Sent::new(Vec::new(), trace.clone());
        sent.write_all(b"{\"a\":1}\n{\"b\"").unwrap();
        sent.write_all(b":2}\n").unwrap();
        let mut seen = Seen::new(
            std::io::BufReader::new(&b"{\"c\":3}\nrest"[..]),
            trace.clone(),
        );
        let mut line = String::new();
        seen.read_line(&mut line).unwrap();
        assert_eq!(line, "{\"c\":3}\n");
        let put = |kind, line: &str| trace.line(kind, line.as_bytes(), line.len());
        use LogKind::{Received, Sent as To, Stderr};
        put(Stderr, "\u{1b}[31moops\u{1b}[0m\u{7}");
        masks.add("p\"w-long");
        masks.add("on");
        put(To, r#"{"token":"p\"w-long","mode":"on","only":1}"#);
        put(Stderr, "on fire");
        put(
            Received,
            r#"{"method":"host.keep.set","params":{"id":"a","value":"kept-1"}}"#,
        );
        put(
            To,
            r#"{"id":7,"method":"secret.get","params":{"name":"a"}}"#,
        );
        put(Received, r#"{"id":7,"method":"host.ask","params":{}}"#);
        // 心跳不记；说到这个字的照记
        put(To, r#"{"method":"ping","params":{"n":1}}"#);
        put(Received, r#"{"method":"pong","params":{"n":1}}"#);
        put(Received, r#"{"id":7,"result":{"value":"taken-1"}}"#);
        put(Received, r#"{"id":8,"result":{"value":"ping"}}"#);
        put(To, r#"{"id":9,"method":"secret.get","params":{}}"#);
        put(Received, r#"{"id":9,"result":{"pass":["taken-2",123456]}}"#);
        assert_eq!(
            all(&journal),
            [
                "→ {\"a\":1}",
                "→ {\"b\":2}",
                "← {\"c\":3}",
                "! oops",
                "→ {\"token\":\"***\",\"mode\":\"***\",\"only\":1}",
                "! on fire",
                "← {\"method\":\"host.keep.set\",\"params\":{\"id\":\"a\",\"value\":\"***\"}}",
                "→ {\"id\":7,\"method\":\"secret.get\",\"params\":{\"name\":\"a\"}}",
                "← {\"id\":7,\"method\":\"host.ask\",\"params\":{}}",
                "← {\"id\":7,\"result\":{\"value\":\"***\"}}",
                "← {\"id\":8,\"result\":{\"value\":\"ping\"}}",
                "→ {\"id\":9,\"method\":\"secret.get\",\"params\":{}}",
                "← {\"id\":9,\"result\":{\"pass\":[\"***\",***]}}",
            ]
        );
    }

    #[test]
    fn 长的截断_写明多长_没收全的密码不留内容() {
        let (journal, _, trace) = trace(false);
        let mut feed = Feed::new(trace.clone(), LogKind::Received);
        let long = "好".repeat(EXTRA);
        feed.take(format!("{long}\n短\n").as_bytes());
        let read = |cut| {
            let ask = LogAsk {
                cut,
                ..LogAsk::default()
            };
            (journal.read(&ask, 0).lines.into_iter())
                .map(|line| (line.text.len(), line.size))
                .collect::<Vec<_>>()
        };
        let whole = long.len() as u64;
        // 不断在字的中间
        assert_eq!(read(10), [(9, whole), (3, 0)]);
        assert_eq!(read(usize::MAX), [(USUAL.line / 3 * 3, whole), (3, 0)]);
        // 存着的没截断、给的时候截断
        assert_eq!(read(2), [(0, whole), (0, 3)]);

        // 问了密码以后来的一行没收全：认不出是不是它
        let ask = r#"{"id":1,"method":"secret.get"}"#;
        trace.line(LogKind::Sent, ask.as_bytes(), ask.len());
        feed.take(format!("{{\"id\":1,\"result\":\"{long}\"}}\n").as_bytes());
        assert_eq!(all(&journal).last().unwrap(), "← ***");
    }

    #[test]
    fn 留最近的一段_接着上次的看_重起了接着记() {
        let (journal, masks, trace) = trace(false);
        let line = "x".repeat(1000);
        for _ in 0..1000 {
            trace.line(LogKind::Stderr, line.as_bytes(), line.len());
        }
        let ask = |limit| LogAsk {
            limit,
            ..LogAsk::default()
        };
        let kept = journal.read(&ask(0), 0).lines;
        assert_eq!(kept.len(), USUAL.all / (1000 + EACH));
        assert_eq!(kept.last().unwrap().seq, 1000);
        assert!(kept.last().unwrap().at > 0);
        assert_eq!(journal.read(&ask(3), 0).lines[0].seq, 998);
        assert!(journal.read(&ask(0), 1000).lines.is_empty());

        // 别处记了马上醒
        let since = std::time::Instant::now();
        let waiting = std::thread::spawn({
            let journal = journal.clone();
            move || journal.wait(1000, Duration::from_secs(20))
        });
        let again = Trace::new(journal.clone(), masks, true);
        again.note(|| fr_core::i18n::tr("已停止").to_string());
        waiting.join().unwrap();
        assert!(since.elapsed() < Duration::from_secs(10));
        let said = |lang| {
            let _lang = fr_core::i18n::scoped(Some(lang));
            journal.read(&ask(0), 1000).lines[0].text.clone()
        };
        assert_eq!(said(fr_core::i18n::Lang::Zh), "已停止");
        assert_ne!(said(fr_core::i18n::Lang::En), "已停止");
    }
}
