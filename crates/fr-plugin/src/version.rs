//! 程序的版本和版本区间。
//!
//! 版本写成 `数字.数字…`，可以带 `-标记`（预发布，比不带的小；标记之间按字典序）。段数不同时缺的段
//! 当 0。区间是 `[since, until)`，两头可以不写（无穷小、无穷大）。

use std::cmp::Ordering;
use std::fmt;

use fr_core::i18n::tr;
use fr_core::tf;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Version {
    nums: Vec<u64>,
    pre: Option<String>,
}

impl Version {
    /// 整段就是一个版本（`1.2.0`、`2.0.0-beta.1`）。
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim();
        let (nums, pre) = match text.split_once('-') {
            Some((nums, pre)) => (nums, Some(pre)),
            None => (text, None),
        };
        if pre.is_some_and(|pre| pre.is_empty() || !pre.chars().all(tag_char)) {
            return None;
        }
        let nums: Vec<u64> = (nums.split('.'))
            .map(|part| match part.bytes().all(|b| b.is_ascii_digit()) {
                true => part.parse().ok(),
                false => None,
            })
            .collect::<Option<_>>()?;
        Some(Version {
            nums,
            pre: pre.map(str::to_string),
        })
    }

    /// 一段话里的第一个版本：第一段 `数字.数字…`（`2.1.353 (Claude Code)`、`codex-cli 0.179.0`、
    /// `opencode v2.5.1`）。单独一个数字不算。
    pub fn find(text: &str) -> Option<Version> {
        let bytes = text.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            if !bytes[at].is_ascii_digit() || (at > 0 && bytes[at - 1] == b'.') {
                at += 1;
                continue;
            }
            let mut end = at;
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
                end += 1;
            }
            let nums = text[at..end].trim_end_matches('.');
            if nums.contains('.') && !nums.contains("..") {
                let mut end = at + nums.len();
                // 紧跟着的 `-标记`
                if bytes.get(end) == Some(&b'-') {
                    let tag = text[end + 1..]
                        .find(|c: char| !tag_char(c))
                        .map_or(text.len(), |len| end + 1 + len);
                    let tag_text = text[end + 1..tag].trim_end_matches('.');
                    if !tag_text.is_empty() {
                        end = end + 1 + tag_text.len();
                    }
                }
                if let Some(version) = Version::parse(&text[at..end]) {
                    return Some(version);
                }
            }
            at = end.max(at + 1);
        }
        None
    }
}

fn tag_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '.'
}

impl Ord for Version {
    fn cmp(&self, other: &Version) -> Ordering {
        let len = self.nums.len().max(other.nums.len());
        for at in 0..len {
            let a = self.nums.get(at).copied().unwrap_or(0);
            let b = other.nums.get(at).copied().unwrap_or(0);
            if a != b {
                return a.cmp(&b);
            }
        }
        match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(a), Some(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let nums: Vec<String> = self.nums.iter().map(u64::to_string).collect();
        f.write_str(&nums.join("."))?;
        match &self.pre {
            Some(pre) => write!(f, "-{pre}"),
            None => Ok(()),
        }
    }
}

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Version, D::Error> {
        let text = String::deserialize(deserializer)?;
        Version::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("版本写法不对：{text}")))
    }
}

/// 一段版本区间 `[since, until)`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<Version>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Version>,
}

impl Range {
    fn has(&self, version: &Version) -> bool {
        self.since.as_ref().is_none_or(|since| version >= since)
            && self.until.as_ref().is_none_or(|until| version < until)
    }
}

/// 几段区间写得对不对：每段不倒着写，各段不重叠。清单装进来时查。
pub fn check(ranges: &[Range]) -> Result<(), String> {
    for range in ranges {
        if let (Some(since), Some(until)) = (&range.since, &range.until)
            && since >= until
        {
            return Err(tf!(
                "版本区间的 since 不早于 until：{since}、{until}",
                since,
                until
            ));
        }
    }
    for (at, a) in ranges.iter().enumerate() {
        for b in &ranges[at + 1..] {
            // 两段不重叠：一段的尾不超过另一段的头
            let apart = |x: &Range, y: &Range| match (&x.until, &y.since) {
                (Some(until), Some(since)) => until <= since,
                _ => false,
            };
            if !apart(a, b) && !apart(b, a) {
                return Err(tr("版本区间重叠").to_string());
            }
        }
    }
    Ok(())
}

/// 这个版本在不在区间里。不写区间是所有版本。认不出版本（`None`）当成最新的：落在到无穷大的那
/// 一段，没有这样的段就是不在。
pub fn covers(ranges: &[Range], version: Option<&Version>) -> bool {
    if ranges.is_empty() {
        return true;
    }
    match version {
        Some(version) => ranges.iter().any(|range| range.has(version)),
        None => ranges.iter().any(|range| range.until.is_none()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn range(since: Option<&str>, until: Option<&str>) -> Range {
        Range {
            since: since.map(v),
            until: until.map(v),
        }
    }

    #[test]
    fn 比大小_缺的段当零_预发布比正式的小() {
        assert!(v("1.2") == v("1.2.0") || v("1.2").cmp(&v("1.2.0")) == Ordering::Equal);
        assert!(v("1.10.0") > v("1.9.9"));
        assert!(v("2.0.0-beta.1") < v("2.0.0"));
        assert!(v("2.0.0-alpha") < v("2.0.0-beta"));
        assert!(Version::parse("1.x").is_none() && Version::parse("").is_none());
        assert!(Version::parse("1.2-").is_none());
        assert_eq!(v("2.0.0-beta.1").to_string(), "2.0.0-beta.1");
    }

    #[test]
    fn 从各家的版本输出里认出来() {
        let find = |text: &str| Version::find(text).map(|v| v.to_string());
        assert_eq!(find("2.1.353 (Claude Code)").as_deref(), Some("2.1.353"));
        assert_eq!(find("codex-cli 0.179.0").as_deref(), Some("0.179.0"));
        assert_eq!(find("opencode v2.5.1").as_deref(), Some("2.5.1"));
        assert_eq!(find("1.2.0\n").as_deref(), Some("1.2.0"));
        assert_eq!(
            find("x 0.180.0-alpha.3 y").as_deref(),
            Some("0.180.0-alpha.3")
        );
        assert_eq!(find("版本 7 号").as_deref(), None);
        assert_eq!(find("node 22. 然后 1.4.").as_deref(), Some("1.4"));
    }

    #[test]
    fn 区间_两头可以不写_认不出当最新() {
        let ranges = [range(None, Some("1.0.0")), range(Some("1.2.0"), None)];
        assert!(check(&ranges).is_ok());
        assert!(covers(&ranges, Some(&v("0.9"))));
        assert!(!covers(&ranges, Some(&v("1.0.0"))));
        assert!(covers(&ranges, Some(&v("1.2.0"))));
        assert!(covers(&ranges, None));
        assert!(!covers(&[range(None, Some("1.0.0"))], None));
        assert!(covers(&[], None) && covers(&[], Some(&v("9"))));
    }

    #[test]
    fn 区间写反_重叠的查得出() {
        assert!(check(&[range(Some("2.0"), Some("1.0"))]).is_err());
        assert!(check(&[range(Some("1.0"), Some("1.0"))]).is_err());
        assert!(check(&[range(None, Some("2.0")), range(Some("1.5"), None)]).is_err());
        assert!(check(&[range(None, None), range(Some("1.5"), None)]).is_err());
        assert!(check(&[range(Some("1.0"), Some("2.0")), range(Some("2.0"), None)]).is_ok());
    }
}
