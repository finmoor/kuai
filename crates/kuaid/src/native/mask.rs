//! 不许写进收发记录、日志、报错里的几段字：人填的密码、插件自己存的密钥，写成 `***`。
//!
//! 认原样写的，也认写在 JSON 字符串里的（`\"`、`\n`、`\u4e2d`）；好几行的每一行也认。Base64、URL 编码过的
//! 认不出来。

use std::borrow::Cow;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use aho_corasick::AhoCorasick;

/// 短于这么长（字节）的只在它单独是一个 JSON 字符串时遮：到处都遮的话，别的字也没法看了
const SHORT: usize = 6;
/// 照开头这么长去找，找到了再比全的
const HEAD: usize = 32;
/// 最多记几个，多了忘掉最早的
const MOST: usize = 1000;

#[derive(Default)]
struct Inner {
    /// 新的在后
    secrets: Vec<String>,
    /// 照 `secrets` 做好的；变了就重做
    finder: Option<Arc<Finder>>,
}

#[derive(Clone, Default)]
pub struct Masks(Arc<Mutex<Inner>>);

struct Finder {
    heads: AhoCorasick,
    /// 和 `heads` 一一对应的全文；两头带引号的（短的）只遮里面
    wholes: Vec<(Vec<u8>, bool)>,
}

impl Masks {
    /// 以后写出去的里面把 `secret` 遮掉。
    pub fn add(&self, secret: &str) {
        if secret.trim().is_empty() {
            return;
        }
        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match inner.secrets.iter().position(|one| one == secret) {
            Some(at) => {
                // 又用到的不算早的
                let again = inner.secrets.remove(at);
                inner.secrets.push(again);
            }
            None => {
                if inner.secrets.len() >= MOST {
                    inner.secrets.remove(0);
                }
                inner.secrets.push(secret.to_string());
                inner.finder = None;
            }
        }
    }

    fn finder(&self) -> Option<Arc<Finder>> {
        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if inner.finder.is_none() && !inner.secrets.is_empty() {
            inner.finder = Finder::new(&inner.secrets).map(Arc::new);
        }
        inner.finder.clone()
    }

    /// `text` 里要遮掉的换成 `***`。
    pub fn bytes<'a>(&self, text: &'a [u8]) -> Cow<'a, [u8]> {
        let Some(finder) = self.finder() else {
            return Cow::Borrowed(text);
        };
        let mut found = finder.find(text);
        // 有转义写法的，解开再找一遍
        if text.contains(&b'\\') {
            let (decoded, escapes) = unescaped(text);
            let more = finder.find(&decoded).into_iter();
            found.extend(more.map(|range| source(&escapes, range)));
        }
        match found.is_empty() {
            true => Cow::Borrowed(text),
            false => Cow::Owned(masked(text, found)),
        }
    }

    /// 同 [`Self::bytes`]。
    pub fn text(&self, text: &str) -> String {
        String::from_utf8_lossy(&self.bytes(text.as_bytes())).into_owned()
    }
}

impl Finder {
    fn new(secrets: &[String]) -> Option<Finder> {
        let mut wholes: Vec<(Vec<u8>, bool)> = Vec::new();
        let mut add = |text: &str, quoted: bool| {
            let whole = match quoted {
                true => format!("\"{text}\""),
                false => text.to_string(),
            };
            let one = (whole.into_bytes(), quoted);
            if !wholes.contains(&one) {
                wholes.push(one);
            }
        };
        for secret in secrets {
            match secret.len() < SHORT {
                true => add(secret, true),
                false => add(secret, false),
            }
            // 写到标准错误输出是一行行来的；前后的空白常常被去掉
            for line in secret.lines().map(str::trim) {
                if line.len() >= SHORT && line != secret {
                    add(line, false);
                }
            }
        }
        let heads = (wholes.iter()).map(|(whole, _)| &whole[..whole.len().min(HEAD)]);
        Some(Finder {
            heads: AhoCorasick::new(heads).ok()?,
            wholes,
        })
    }

    /// 要遮的几段，可能重叠。
    fn find(&self, text: &[u8]) -> Vec<Range<usize>> {
        (self.heads.find_overlapping_iter(text))
            .filter_map(|head| {
                let (whole, quoted) = &self.wholes[head.pattern().as_usize()];
                let inner = usize::from(*quoted);
                (text[head.start()..].starts_with(whole))
                    .then(|| head.start() + inner..head.start() + whole.len() - inner)
            })
            .collect()
    }
}

/// `ranges` 那几段换成 `***`，叠着的并成一段。
fn masked(text: &[u8], mut ranges: Vec<Range<usize>>) -> Vec<u8> {
    ranges.sort_by_key(|range| range.start);
    let mut out = Vec::with_capacity(text.len());
    let mut from = 0;
    for range in ranges {
        if range.start >= from {
            out.extend_from_slice(&text[from..range.start]);
            out.extend_from_slice(b"***");
        }
        from = from.max(range.end);
    }
    out.extend_from_slice(&text[from..]);
    out
}

/// 一处转义：解开以后、原来各在哪一段。
struct Escape {
    decoded: Range<usize>,
    source: Range<usize>,
}

/// 把 `\n`、`\"`、`\u4e2d` 这样的写法解开。
fn unescaped(text: &[u8]) -> (Vec<u8>, Vec<Escape>) {
    let (mut out, mut escapes) = (Vec::with_capacity(text.len()), Vec::new());
    let mut from = 0;
    while let Some(at) = (text[from..].iter().position(|byte| *byte == b'\\')).map(|at| from + at) {
        out.extend_from_slice(&text[from..at]);
        let Some((c, len)) = escape(&text[at..]) else {
            // 不是转义：`\` 就是它自己
            out.push(b'\\');
            from = at + 1;
            continue;
        };
        let start = out.len();
        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        from = at + len;
        escapes.push(Escape {
            decoded: start..out.len(),
            source: at..from,
        });
    }
    out.extend_from_slice(&text[from..]);
    (out, escapes)
}

/// `text` 开头的一处转义：是哪个字，占几个字节。
fn escape(text: &[u8]) -> Option<(char, usize)> {
    let c = match text.get(1)? {
        b'n' => '\n',
        b'r' => '\r',
        b't' => '\t',
        b'b' => '\u{8}',
        b'f' => '\u{c}',
        b'u' => {
            let unit = |at: usize| {
                let hex = text.get(at..at + 4).filter(|hex| hex.is_ascii())?;
                u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()
            };
            let first = unit(2)?;
            if !(0xd800..0xdc00).contains(&first) {
                return Some((char::from_u32(first)?, 6));
            }
            let second = unit(8).filter(|_| text[6..].starts_with(b"\\u"))?;
            let low = second.checked_sub(0xdc00).filter(|low| *low < 0x400)?;
            let c = 0x10000 + ((first - 0xd800) << 10) + low;
            return Some((char::from_u32(c)?, 12));
        }
        c @ (b'"' | b'\\' | b'/' | b'\'') => char::from(*c),
        _ => return None,
    };
    Some((c, 2))
}

/// 解开以后的一段是原来的哪一段。
fn source(escapes: &[Escape], range: Range<usize>) -> Range<usize> {
    // 第 `at` 个字节在原来的哪几个字节里
    let of = |at: usize| {
        let before = escapes.partition_point(|one| one.decoded.start <= at);
        let Some(last) = before.checked_sub(1).map(|last| &escapes[last]) else {
            return at..at + 1;
        };
        match last.decoded.contains(&at) {
            true => last.source.clone(),
            false => {
                let at = last.source.end + (at - last.decoded.end);
                at..at + 1
            }
        }
    };
    of(range.start).start..of(range.end - 1).end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masks(secrets: &[&str]) -> Masks {
        let masks = Masks::default();
        secrets.iter().for_each(|one| masks.add(one));
        masks
    }

    #[test]
    fn 原样的_转义过的_都遮掉() {
        let masks = masks(&[r#"p"w\new-长"#, "🔑key-1", "abc123"]);
        let same = |text: &str| assert_eq!(masks.text(text), text);
        for text in [
            // 原样；kuaid 的 JSON；Python 的 json.dumps；大小写不同的写法
            r#"用 p"w\new-长 登录"#,
            r#"用 p\"w\\new-长 登录"#,
            r#"用 p\"w\\new-\u957f 登录"#,
            r#"用 p\u0022w\u005Cnew-\u957F 登录"#,
        ] {
            assert_eq!(masks.text(text), "用 *** 登录");
        }
        assert_eq!(masks.text(r"\ud83d\udd11key-1\n"), r"***\n");
        assert_eq!(masks.text("https://a/bot🔑key-1/x"), "https://a/bot***/x");
        // 前后的转义原样留着
        assert_eq!(masks.text(r"\tabc123\\ C:\u"), r"\t***\\ C:\u");
        same(r"\ud83d\n \u12 \x \");
        same("abc12");
    }

    #[test]
    fn 短的只在单独是一个字符串时遮_好几行的每一行也遮() {
        let masks = masks(&[
            "on",
            "BEGIN KEY\n  line-one \nxy\nline-two\n",
            "  spaced-out\n",
        ]);
        assert_eq!(
            masks.text(r#"{"a":"on","b":"only on","c":on}"#),
            r#"{"a":"***","b":"only on","c":on}"#
        );
        assert_eq!(masks.text(r#""{\"a\":\"on\"}""#), r#""{\"a\":\"***\"}""#);
        assert_eq!(masks.text("line-one"), "***");
        assert_eq!(masks.text("> line-two <"), "> *** <");
        assert_eq!(masks.text("xy spaced-out"), "xy ***");
        assert_eq!(
            masks.text(r#"["BEGIN KEY\n  line-one \nxy\nline-two\n"]"#),
            r#"["***"]"#
        );
    }

    #[test]
    fn 重叠的一起遮_长的比全了才算_太多了忘掉最早的() {
        let long = "k".repeat(100);
        let masks = masks(&["token-abc", "abc-token", &long]);
        assert_eq!(masks.text("token-abc-token!"), "***!");
        assert_eq!(masks.text(&format!("{long}.")), "***.");
        let short = "k".repeat(90);
        assert_eq!(masks.text(&short), short);
        for n in 0..MOST - 1 {
            masks.add(&format!("other-{n}"));
        }
        assert_eq!(masks.text("abc-token"), "abc-token");
        assert_eq!(masks.text(&long), "***");
    }
}
