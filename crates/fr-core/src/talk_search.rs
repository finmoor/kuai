//! 搜对话（`session.search`）：一台主机上各家程序存着的全部对话，不限目录，不管是不是在 Kuai 里开的。
//! 各家由做「会话」那一组的插件搜（`sessions.search`），kuaid 合起来，新的在前。
//!
//! 不建索引，一次搜一小段时间：搜到哪了写在 [`Found::cursor`] 里，客户端带着它接着要，直到没有。所以一页
//! 可能一条也没有、后面还有。
//!
//! 打开一个对话以后「在此对话中搜索」：客户端手上的自己数，更早的、还没读到的问 `chat.find`
//! （[`FindAsk`]），一段一段往前。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent::{Body, History, Item};
use crate::protocol::SessionStart;

/// 参数是 [`Ask`]，回 [`Found`]。
pub const METHOD: &str = "session.search";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    /// 照字面找，不分大小写
    pub query: String,
    /// 只搜这几家（程序表里的编号），空的是全部
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<String>,
    /// 一次给几个对话上下；0 是 kuaid 定
    #[serde(default)]
    pub limit: usize,
    /// 上一页回的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// 新的在前。慢的那家晚一页才到，可能比前面几页的新：各端合起来照 `updated` 排
    #[serde(default)]
    pub talks: Vec<Talk>,
    /// 还没搜完：带着它接着要。没有是搜完了
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// 没搜成的几家（程序编号 → 原因）：这一次搜索里不再搜它
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub failed: BTreeMap<String, String>,
    /// 这台主机上搜得了的几家，不管这次要了哪几家
    #[serde(default)]
    pub programs: Vec<String>,
    /// [`PAST`]：在哪个会话里问的，它的目录现在在哪个 Git 分支上；不在分支上是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
}

/// 一个有命中的对话。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Talk {
    /// 指这个对话，原样带给 `chat.read` 就能看
    #[serde(rename = "ref")]
    pub reference: Value,
    /// 程序编号、程序那边的会话号、在哪个目录
    pub program: String,
    pub conversation: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub title: String,
    /// 最近一次写是什么时候（1970 年以来的毫秒数）
    #[serde(default)]
    pub updated: u64,
    /// 最近一次说话时在哪个 Git 分支上；不知道是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    /// 正开着它的终端会话（休眠的也算）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// 没开着、归档了的：归档的编号。两样都没有的不是在 Kuai 里开的（或归档已经删了）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<String>,
    /// 「继续」照哪个预设起；不知道怎么起的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<SessionStart>,
    /// 命中的几条，照对话里的先后；最多 [`HITS`] 条，`more` 是后面还有几条
    #[serde(default)]
    pub hits: Vec<Hit>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more: usize,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// 一家程序有过的对话，新的在前（「恢复会话」列的）：参数是 [`PastAsk`]，回 [`Found`]，`hits` 都空着。
pub const PAST: &str = "session.past";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PastAsk {
    /// 在哪个会话里问的：配置目录照它的。空的照程序默认的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// 程序表里的编号
    pub program: String,
    /// 只要这个目录的；空的是全部目录
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub limit: usize,
    /// 上一页回的 [`Found::cursor`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// `chat.read` 的参数：只读地看一个不在 Kuai 里开着、也没归档的对话。回 [`History`]，翻法同
/// `term.transcript`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReadAsk {
    /// 指哪个对话：[`Talk::reference`]、`conversations.list` 给的，原样带回
    #[serde(rename = "ref")]
    pub reference: Value,
    /// 同 [`crate::agent::HistoryAsk::sub`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
    /// 看第几条以前的：上一页回的 `first`；0 是最后一页
    #[serde(default)]
    pub before: usize,
    #[serde(default)]
    pub limit: usize,
}

/// `chat.find` 的参数：一个对话里第 `before` 条以前的有几处。回 [`Finds`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FindAsk {
    /// 会话、归档的编号，同 `chat.history`、`term.transcript`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// 不在 Kuai 里开着、也没归档的：同 [`ReadAsk::reference`]
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<Value>,
    /// 同 [`crate::agent::HistoryAsk::sub`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
    /// 同 [`Ask::query`]
    pub query: String,
    /// 手上的从第几条起
    pub before: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finds {
    /// 有命中的各条，照先后
    pub hits: Vec<FindHit>,
    /// 看到了第几条：接着往前看的 `before`；0 是看完了
    pub first: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindHit {
    pub item: String,
    /// 这一条里有几处
    pub count: usize,
}

impl Finds {
    pub fn of(word: &Word, page: &History) -> Finds {
        let hits = page.items.iter().filter_map(|item| {
            let count = word.marks(said(item)?.1).count();
            (count > 0).then(|| FindHit {
                item: item.id.clone(),
                count,
            })
        });
        Finds {
            hits: hits.collect(),
            first: page.first,
        }
    }
}

/// 一条里能搜的字：用户说的、程序回答的、发来的文件带的话。别的（工具的输出、想的过程）不搜。
pub fn said(item: &Item) -> Option<(Role, &str)> {
    match &item.body {
        Body::User { text, .. } => Some((Role::User, text)),
        Body::Assistant { text } | Body::Sent { text, .. } => Some((Role::Assistant, text)),
        _ => None,
    }
}

/// 命中的一条：一句话、一段回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hit {
    /// 对话里的哪一条（[`crate::agent::Item::id`]）
    pub item: String,
    #[serde(default)]
    pub role: Role,
    /// 头一处命中前后的一段，连成一行；命中的字用 [`Word::marks`] 标
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// 用户说的
    #[default]
    User,
    /// 程序回答的
    Assistant,
}

/// 一个对话最多列几条。
pub const HITS: usize = 20;
/// 片段里命中的字前面、后面最多几个字
const LEAD: usize = 24;
const TRAIL: usize = 84;

/// 要找的字：照字面，不分大小写。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word(Vec<char>);

/// 不分大小写比的时候一个字算成什么。变成几个字的（`İ`）只取头一个。
fn fold(one: char) -> char {
    match one.is_ascii() {
        true => one.to_ascii_lowercase(),
        false => one.to_lowercase().next().unwrap_or(one),
    }
}

impl Word {
    /// 两头的空白去掉；什么都没有的是 None。
    pub fn new(query: &str) -> Option<Word> {
        let word: Vec<char> = query.trim().chars().map(fold).collect();
        (!word.is_empty()).then_some(Word(word))
    }

    /// 各处命中从哪个字节到哪个字节，不重叠。
    pub fn marks(&self, text: &str) -> impl Iterator<Item = (usize, usize)> {
        let mut from = 0;
        std::iter::from_fn(move || {
            let (start, end) = self.next(text, from)?;
            from = end;
            Some((start, end))
        })
    }

    pub fn is_in(&self, text: &str) -> bool {
        self.next(text, 0).is_some()
    }

    fn next(&self, text: &str, from: usize) -> Option<(usize, usize)> {
        let (first, rest) = self.0.split_first()?;
        (text[from..].char_indices())
            .filter(|(_, one)| fold(*one) == *first)
            .find_map(|(at, one)| {
                let start = from + at;
                let mut end = start + one.len_utf8();
                for wanted in rest {
                    let one = text[end..]
                        .chars()
                        .next()
                        .filter(|one| fold(*one) == *wanted)?;
                    end += one.len_utf8();
                }
                Some((start, end))
            })
    }

    /// 头一处命中前后的一段，连成一行；截掉的地方写 `…`。没有命中的给开头。前面尽量从标点、空白后面
    /// 起，不把一个词切开。
    pub fn around(&self, text: &str) -> String {
        let (start, end) = self.next(text, 0).unwrap_or((0, 0));
        let lead: Vec<char> = (text[..start].chars().rev()).take(LEAD + 1).collect();
        let mut before: Vec<char> = lead.iter().rev().copied().collect();
        let mut cut = before.len() > LEAD;
        if cut {
            before.remove(0);
            let stop = |one: &char| one.is_whitespace() || "，。：；、,.:;".contains(*one);
            // 太靠近命中的不算：前面要留几个字
            let near = before.len().saturating_sub(2);
            if let Some(at) = before[..near].iter().position(stop) {
                before.drain(..=at);
            }
        }
        cut |= text[..start].chars().count() > before.len();
        let after: String = text[end..].chars().take(TRAIL).collect();
        let more = text[end..].len() > after.len();
        let before: String = before.into_iter().collect();
        let line = format!("{before}{}{after}", &text[start..end]);
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        let mark = |on: bool| if on { "…" } else { "" };
        format!("{}{line}{}", mark(cut), mark(more))
    }

    /// 一段回答去掉 Markdown 的记号（粗体、代码、标题、表格的框），再给 [`Word::around`]：连成一行以后记号
    /// 只剩碍眼。要找的字里就有记号、去掉便对不上的照原样。
    pub fn plain(&self, text: &str) -> String {
        let lines = text.lines().map(str::trim).filter(|line| {
            let ruled = line.contains("--") && line.chars().all(|one| "|:- ".contains(one));
            !ruled && !line.starts_with("```")
        });
        let lines = lines.map(|line| {
            let title = line.trim_start_matches('#');
            let line = match title.starts_with(' ') {
                true => title.trim_start(),
                false => line,
            };
            let line = match line.strip_prefix('|') {
                Some(row) => {
                    let cells = row.split('|').map(str::trim);
                    let cells: Vec<&str> = cells.filter(|cell| !cell.is_empty()).collect();
                    cells.join(" | ")
                }
                None => line.to_string(),
            };
            line.replace("**", "").replace('`', "")
        });
        let plain = lines.collect::<Vec<_>>().join("\n");
        match self.is_in(&plain) {
            true => plain,
            false => text.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 照字面找_不分大小写() {
        assert_eq!(Word::new("  "), None);
        let word = Word::new(" Retry ").unwrap();
        let text = "retry、RETRY，retr";
        let marks: Vec<&str> = word.marks(text).map(|(from, to)| &text[from..to]).collect();
        assert_eq!(marks, ["retry", "RETRY"]);
        let word = Word::new("ошибка a.b").unwrap();
        assert!(word.is_in("Ошибка A.B"));
        assert!(!word.is_in("ошибка axb"));
        // 从头再找时不漏：aab 在 aaab 里
        assert!(Word::new("aab").unwrap().is_in("aaab"));
    }

    #[test]
    fn 片段_一行_前后截断() {
        let word = Word::new("重试").unwrap();
        assert_eq!(word.around("失败后\n  重试 2 次"), "失败后 重试 2 次");
        let long = format!("{}。先看日志，再重试{}", "甲".repeat(40), "乙".repeat(200));
        let cut = word.around(&long);
        assert_eq!(cut, format!("…先看日志，再重试{}…", "乙".repeat(84)));
        // 前面一个标点也没有的照字数截
        let cut = word.around(&format!("{}重试", "甲".repeat(40)));
        assert_eq!(cut, format!("…{}重试", "甲".repeat(24)));
        assert_eq!(word.around("没有"), "没有");
    }

    #[test]
    fn 片段_去掉记号() {
        let plain = |word: &str, text: &str| {
            let word = Word::new(word).unwrap();
            word.around(&word.plain(text))
        };
        let text = "## 结论\n- **重试**两次，见 `retry.rs`\n```rust\nfn retry() {}\n```";
        assert_eq!(
            plain("重试", text),
            "结论 - 重试两次，见 retry.rs fn retry() {}"
        );
        let table = "| 步骤 | 说明 |\n|---|:--:|\n| | 重试 | 10 秒 |";
        assert_eq!(plain("重试", table), "步骤 | 说明 重试 | 10 秒");
        // `#` 后面没有空格的不是标题；找的就是记号的照原样
        assert_eq!(plain("12", "#12 已合并"), "#12 已合并");
        assert_eq!(plain("`retry", text), text.replace('\n', " "));
    }
}
