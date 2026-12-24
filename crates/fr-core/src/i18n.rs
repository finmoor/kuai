//! 界面语言。
//!
//! 源码里直接写中文，中文原文就是查表的键：`tr("提交")` 在中文界面下原样返回，在英文界面下
//! 去 `locales/en.json` 里查译文，查不到仍然返回中文（不会出现空白或键名）。带变量的句子用
//! [`tf!`](crate::tf)：`tf!("移除主机 {name}？", name = server.name)`，占位符按名字填，
//! 译文里可以调换占位符的先后。
//!
//! 语言是进程级的：切换以后重画界面，各处的 `tr` 就返回新语言的文字。已经显示出来的通知、
//! 存进状态里的字符串不会跟着变。kuaid 同时服务说不同语言的客户端：处理一个客户端的请求时用
//! [`scoped`] 把这个线程换成它的语言。

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

/// 设置里选的语言。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    /// 跟着系统的显示语言：中文系统用中文，其他用英文
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en")]
    English,
}

impl Language {
    pub const ALL: [Language; 3] = [Language::System, Language::Chinese, Language::English];

    /// 语言自己的名字，不翻译：不认识当前界面语言的人也要能找到自己的语言。
    pub fn label(self) -> &'static str {
        match self {
            Language::System => tr("跟随系统"),
            Language::Chinese => "简体中文",
            Language::English => "English",
        }
    }

    /// 实际用哪种：`System` 按系统的显示语言定。
    pub fn resolve(self) -> Lang {
        match self {
            Language::Chinese => Lang::Zh,
            Language::English => Lang::En,
            Language::System => {
                if system_is_chinese() {
                    Lang::Zh
                } else {
                    Lang::En
                }
            }
        }
    }
}

/// 实际生效的语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

impl Lang {
    /// 组件库（gpui-component）认的语言代码。
    pub fn code(self) -> &'static str {
        match self {
            Lang::Zh => "zh-CN",
            Lang::En => "en",
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set_lang(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

thread_local! {
    /// 这个线程临时用的语言（[`scoped`]），没设时用进程的
    static SCOPED: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// 这个线程在这期间用 `lang`（`None` 是用进程的），离开作用域时换回原来的。
pub fn scoped(lang: Option<Lang>) -> LangScope {
    LangScope(SCOPED.with(|scoped| scoped.replace(lang)))
}

/// [`scoped`] 的作用域，丢掉时换回原来的语言。
pub struct LangScope(Option<Lang>);

impl Drop for LangScope {
    fn drop(&mut self) {
        SCOPED.with(|scoped| scoped.set(self.0));
    }
}

impl Lang {
    /// 从语言代码认：`zh`、`zh-CN`、`zh_CN.UTF-8` 是中文，`en`、`en-US` 是英文，别的不认。
    pub fn parse(code: &str) -> Option<Lang> {
        let code = code.trim().to_ascii_lowercase();
        if code.starts_with("zh") {
            Some(Lang::Zh)
        } else if code.starts_with("en") {
            Some(Lang::En)
        } else {
            None
        }
    }
}

pub fn lang() -> Lang {
    if let Some(lang) = SCOPED.with(Cell::get) {
        return lang;
    }
    if CURRENT.load(Ordering::Relaxed) == Lang::En as u8 {
        Lang::En
    } else {
        Lang::Zh
    }
}

/// 两种语言各写了一份的名字，照现在的语言挑：没写英文的用中文的，都没写用编号。
pub fn either<'a>(zh: &'a str, en: &'a str, id: &'a str) -> &'a str {
    match (lang(), en.is_empty(), zh.is_empty()) {
        (Lang::En, false, _) => en,
        (_, _, false) => zh,
        _ => id,
    }
}

/// 几句话接成一段：英文两句之间空一格，中文不空。空的不算。
pub fn sentences<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let gap = match lang() {
        Lang::En => " ",
        Lang::Zh => "",
    };
    let parts: Vec<&str> = (parts.into_iter()).filter(|one| !one.is_empty()).collect();
    parts.join(gap)
}

/// 中文原文 → 英文。文件在编译时嵌进程序。
fn english() -> &'static HashMap<&'static str, &'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let table: HashMap<String, String> =
            serde_json::from_str(include_str!("../locales/en.json")).unwrap_or_default();
        // 表在整个运行期间都要用，泄漏掉换成 'static 的引用，查表不用再复制字符串
        table
            .into_iter()
            .filter(|(_, en)| !en.is_empty())
            .map(|(zh, en)| (&*zh.leak(), &*en.leak()))
            .collect()
    })
}

/// 按当前语言给出这句话。
pub fn tr(text: &'static str) -> &'static str {
    match lang() {
        Lang::Zh => text,
        Lang::En => english().get(text).copied().unwrap_or(text),
    }
}

/// 同一个词在不同的地方要翻成不同的英文时用：`trc("分组", "分支")` 在中文界面下还是「分支」，
/// 英文界面下查「分支|分组」这一条（侧栏分组的标题是 Branches，工具栏按钮上的是 Branch）；
/// 没有这一条就退回 `tr("分支")`。
pub fn trc(context: &'static str, text: &'static str) -> &'static str {
    match lang() {
        Lang::Zh => text,
        Lang::En => {
            let key = format!("{text}|{context}");
            english()
                .get(key.as_str())
                .copied()
                .unwrap_or_else(|| tr(text))
        }
    }
}

/// 标记一句以后要拿去 [`tr`] 的话，本身什么也不做。用在常量里（那里不能调 `tr`）：
/// 写成 `tr_key("默认浅色")`，显示时再 `tr(名字)`。有了这个标记，检查译文全不全的测试才找得到它。
pub const fn tr_key(text: &'static str) -> &'static str {
    text
}

/// 别处写好的一句中文（存下来的、常驻进程给的）换成界面语言：整句认得的，或者是照哪一句填出来的。认不出的、
/// 界面是中文的是 None。
pub fn restate(text: &str) -> Option<String> {
    match lang() {
        Lang::Zh => None,
        Lang::En => restated(text, 0),
    }
}

fn restated(text: &str, depth: u8) -> Option<String> {
    if let Some(en) = english().get(text) {
        return Some(en.to_string());
    }
    if depth > 2 || !text.contains(ideograph) {
        return None;
    }
    // 对得上几句的，用写死的字最多的那一句
    let (template, values) = (templates().iter())
        .filter_map(|one| Some((one, one.values(text)?)))
        .max_by_key(|(one, _)| one.weight)?;
    let values: Vec<String> = (values.into_iter())
        .map(|value| restated(value, depth + 1).unwrap_or_else(|| value.to_string()))
        .collect();
    let args: Vec<(&str, &dyn Display)> = (template.names.iter().zip(&values))
        .map(|(name, value)| (*name, value as &dyn Display))
        .collect();
    Some(fill(template.en, &args))
}

fn ideograph(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

/// 译文表里带变量的一句，拆开。
struct Template {
    /// 变量之间写死的字，头尾各有一段（可以是空的）
    pieces: Vec<&'static str>,
    names: Vec<&'static str>,
    /// 写死的有几个字，其中几个汉字
    weight: usize,
    solid: usize,
    en: &'static str,
}

impl Template {
    fn new(zh: &'static str, en: &'static str) -> Option<Template> {
        let (mut pieces, mut names) = (Vec::new(), Vec::new());
        let mut rest = zh;
        while let Some((before, after)) = rest.split_once('{') {
            let (name, after) = after.split_once('}')?;
            pieces.push(before);
            names.push(name);
            rest = after;
        }
        pieces.push(rest);
        let fixed = || pieces.iter().flat_map(|one| one.chars());
        let (weight, solid) = (fixed().count(), fixed().filter(|c| ideograph(*c)).count());
        // 带场合的（`词|场合`）不是整句；两个变量挨着的分不开
        let glued = pieces.windows(2).skip(1).any(|two| two[0].is_empty());
        (!names.is_empty() && solid > 0 && !glued && !zh.contains('|')).then_some(Template {
            pieces,
            names,
            weight,
            solid,
            en,
        })
    }

    /// `text` 是照这一句填的：各个变量填的什么。
    fn values<'a>(&self, text: &'a str) -> Option<Vec<&'a str>> {
        let (first, rest) = self.pieces.split_first()?;
        let (last, middle) = rest.split_last()?;
        let mut left = text.strip_prefix(first)?.strip_suffix(last)?;
        let mut values = Vec::new();
        for piece in middle {
            let (value, after) = left.split_once(piece)?;
            values.push(value);
            left = after;
        }
        values.push(left);
        // 只写死一个字的（`{n} 秒`）只认数；`；` 后面是另一句
        let number = |value: &&str| value.chars().all(|c| c.is_ascii_digit());
        let fits = (values.iter()).all(|value| !value.is_empty() && !value.contains('；'))
            && (self.solid > 1 || values.iter().all(number));
        fits.then_some(values)
    }
}

fn templates() -> &'static [Template] {
    static ALL: OnceLock<Vec<Template>> = OnceLock::new();
    ALL.get_or_init(|| {
        (english().iter())
            .filter_map(|(zh, en)| Template::new(zh, en))
            .collect()
    })
}

/// 这句话有没有英文译文（测试用）。
pub fn has_english(text: &str) -> bool {
    english().contains_key(text)
}

/// 把 `{名字}` 换成对应的值。模板里没有的名字忽略，没给值的占位符原样留着。
///
/// 英文分单复数：译文里写 `{n} {n|file|files}`，n 是 1 时用前一个词，否则用后一个。
pub fn fill(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) => {
                let key = &after[..close];
                let mut parts = key.splitn(3, '|');
                let wanted = parts.next().unwrap_or_default();
                let forms = parts.next().zip(parts.next());
                match args.iter().find(|(name, _)| *name == wanted) {
                    Some((_, value)) => match forms {
                        Some((one, other)) => {
                            out.push_str(if value.to_string() == "1" { one } else { other })
                        }
                        None => out.push_str(&value.to_string()),
                    },
                    None => {
                        out.push('{');
                        out.push_str(key);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 带变量的句子：`tf!("{op}失败", op)`、`tf!("还有 {n} 个文件有冲突", n = conflicts)`。
/// 变量和占位符同名时可以只写名字。
#[macro_export]
macro_rules! tf {
    ($tpl:literal $(, $key:ident $(= $val:expr)?)* $(,)?) => {
        $crate::i18n::fill(
            $crate::i18n::tr($tpl),
            &[$((stringify!($key), &$crate::tf!(@val $key $(, $val)?) as &dyn ::std::fmt::Display)),*],
        )
    };
    (@val $key:ident) => { $key };
    (@val $key:ident, $val:expr) => { $val };
}

#[cfg(windows)]
fn system_is_chinese() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY：没有参数，只读系统设置
    let id = unsafe { GetUserDefaultUILanguage() };
    // 语言标识的低 10 位是主语言，0x04 是中文
    id & 0x3ff == 0x04
}

/// 按 POSIX 的先后：`LC_ALL`、`LC_MESSAGES`、`LANG`，第一个不空的说了算。
#[cfg(not(windows))]
fn system_is_chinese() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|lang| lang.starts_with("zh"))
}

#[cfg(test)]
mod tests {
    use super::{Lang, fill, scoped, sentences};

    #[test]
    fn 填好的句子认得出是照哪一句填的() {
        let _en = scoped(Some(Lang::En));
        assert_eq!(super::restate("没有这样一句中文"), None);
        assert_eq!(super::restate("no Chinese"), None);
        // 表里每一句都试：填上 7，换出来的和直接填英文的一样；同样的话有几种英文的随便哪一种
        let spots = |text: &str| -> Vec<(String, String)> {
            (text.split('{').skip(1))
                .filter_map(|part| Some((part.split_once('}')?.0.to_string(), "7".to_string())))
                .collect()
        };
        let put = |text: &str, spots: &[(String, String)]| {
            let args: Vec<(&str, &dyn std::fmt::Display)> = (spots.iter())
                .map(|(name, value)| (name.as_str(), value as &dyn std::fmt::Display))
                .collect();
            fill(text, &args)
        };
        let mut all: std::collections::HashMap<String, Vec<String>> = Default::default();
        for (zh, en) in super::english() {
            if super::Template::new(zh, en).is_some() {
                let spots = spots(zh);
                all.entry(put(zh, &spots))
                    .or_default()
                    .push(put(en, &spots));
            }
        }
        assert!(all.len() > 500);
        let wrong: Vec<_> = (all.iter())
            .filter_map(|(zh, en)| {
                let got = super::restate(zh)?;
                (!en.contains(&got)).then_some((zh, en, got))
            })
            .collect();
        assert!(
            wrong.is_empty(),
            "{} 句：{:#?}",
            wrong.len(),
            &wrong[..wrong.len().min(12)]
        );
    }

    #[test]
    fn 几句话接成一段_英文中间空一格() {
        let _en = scoped(Some(Lang::En));
        assert_eq!(sentences(["One.", "", "Two."]), "One. Two.");
        let _zh = scoped(Some(Lang::Zh));
        assert_eq!(sentences(["一。", "二。"]), "一。二。");
    }

    #[test]
    fn 占位符按名字填() {
        let n = 3;
        assert_eq!(
            fill("还有 {n} 个文件有冲突", &[("n", &n)]),
            "还有 3 个文件有冲突"
        );
        // 译文里换了先后也行
        assert_eq!(
            fill("{b} before {a}", &[("a", &"x"), ("b", &"y")]),
            "y before x"
        );
        // 没给值的占位符、落单的花括号原样留着
        assert_eq!(fill("{a} {zz} {", &[("a", &1)]), "1 {zz} {");
        // 英文的单复数
        let plural = "{n} {n|file|files}";
        assert_eq!(fill(plural, &[("n", &1)]), "1 file");
        assert_eq!(fill(plural, &[("n", &0)]), "0 files");
        assert_eq!(fill(plural, &[("n", &12)]), "12 files");
    }

    /// `text`（从一个属性开始）是不是测试模块：属性后面是 `mod`。单个测试用的函数不算。
    fn opens_test_module(text: &str) -> bool {
        let mut item = text;
        while let Some(rest) = item.strip_prefix("#[") {
            item = rest
                .split_once(']')
                .map_or("", |(_, rest)| rest)
                .trim_start();
        }
        if let Some(rest) = item.strip_prefix("pub") {
            item = rest.trim_start();
            if item.starts_with('(') {
                item = item
                    .split_once(')')
                    .map_or("", |(_, rest)| rest)
                    .trim_start();
            }
        }
        item.starts_with("mod ")
    }

    /// 去掉测试模块（`#[cfg(test)]`、`#[cfg(all(test, …))]` 下面的 `mod`），到同样缩进的 `}` 为止。
    /// 测试模块可能嵌在别的模块里、后面还有代码；源码都经过 rustfmt，按缩进找结尾就够了。
    fn strip_test_modules(source: &str) -> String {
        let lines: Vec<&str> = source.lines().collect();
        let mut kept = Vec::with_capacity(lines.len());
        let mut i = 0;
        while i < lines.len() {
            let trimmed = lines[i].trim_start();
            let attr =
                trimmed.starts_with("#[cfg(test)]") || trimmed.starts_with("#[cfg(all(test,");
            if attr && opens_test_module(lines[i..].join("\n").trim_start()) {
                let indent = &lines[i][..lines[i].len() - trimmed.len()];
                let close = format!("{indent}}}");
                // `mod` 那一行自己写完了（`mod tests { … }`）就到那一行
                let head = lines[i..]
                    .iter()
                    .position(|line| line.contains("mod "))
                    .unwrap_or(0);
                let end = match lines[i + head].trim_end().ends_with('}') {
                    true => Some(head),
                    false => lines[i..].iter().position(|line| *line == close),
                };
                match end {
                    Some(n) => i += n + 1,
                    None => break,
                }
                continue;
            }
            kept.push(lines[i]);
            i += 1;
        }
        kept.join("\n")
    }

    /// 一段源码里拿去翻译的话：`tr("…")`、`tf!("…"`、`tr_key("…")` 的第一个参数。
    /// 注释行和测试模块不算。
    fn keys_in(source: &str) -> Vec<String> {
        let code: String = strip_test_modules(source)
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut keys = Vec::new();
        for marker in ["tr(", "tf!(", "tr_key("] {
            let mut rest = code.as_str();
            while let Some(at) = rest.find(marker) {
                let before = rest[..at].chars().next_back();
                let after = rest[at + marker.len()..].trim_start();
                rest = &rest[at + marker.len()..];
                // 前面还连着字母的是别的函数（`str(`、`attr(`）
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                if let Some(literal) = after.strip_prefix('"') {
                    keys.push(unescape(literal));
                }
            }
        }
        // trc("场合", "词")：查的是「词|场合」
        let mut rest = code.as_str();
        while let Some(at) = rest.find("trc(") {
            let before = rest[..at].chars().next_back();
            let after = rest[at + 4..].trim_start();
            rest = &rest[at + 4..];
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let Some(literal) = after.strip_prefix('"') else {
                continue;
            };
            let context = unescape(literal);
            // 跳过第一个字面量，找第二个
            let Some(end) = literal.find('"') else {
                continue;
            };
            let second = literal[end + 1..]
                .trim_start()
                .trim_start_matches(',')
                .trim_start();
            if let Some(literal) = second.strip_prefix('"') {
                keys.push(format!("{}|{context}", unescape(literal)));
            }
        }
        keys
    }

    /// 读一个 Rust 字符串字面量（开头的引号已经去掉），读到结尾的引号为止。
    fn unescape(literal: &str) -> String {
        let mut out = String::new();
        let mut chars = literal.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    // 行尾的反斜杠：这一行到下一行开头的空白都不算
                    Some('\n') | Some('\r') => {
                        while chars.peek().is_some_and(|c| c.is_whitespace()) {
                            chars.next();
                        }
                    }
                    Some(other) => out.push(other),
                    None => break,
                },
                c => out.push(c),
            }
        }
        out
    }

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    /// 一句话里的占位符，排好序。
    fn placeholders(text: &str) -> Vec<&str> {
        let mut found: Vec<&str> = text
            .split('{')
            .skip(1)
            .filter_map(|part| part.split_once('}').map(|(name, _)| name))
            // `{n|file|files}` 算 n
            .map(|name| name.split('|').next().unwrap_or(name))
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    #[test]
    fn 认得出源码里拿去翻译的话() {
        let source = r#"
            // 注释里的 tr("不算")
            let a = tr("提交");
            let b = tf!("还有 {n} 个", n = 1);
            let c = attr("也不算");
            const D: &str = tr_key("默认浅色");
            let e = tr(
                "折了行的\
                 一句话",
            );
            let f = tr(name);
            let g = trc("分组", "分支");
            #[cfg(test)]
            fn helper() {}
            let h = tr("测试函数后面的照算");
            mod inner {
                #[cfg(test)]
                mod tests {
                    fn y() { tr("嵌着的测试模块不算"); }
                }
                fn z() { tr("测试模块后面的照算"); }
            }
            #[cfg(test)]
            pub(crate) mod tests { fn x() { tr("测试里的不算"); } }
        "#;
        let mut keys = keys_in(source);
        keys.sort();
        assert_eq!(
            keys,
            [
                "分支|分组",
                "折了行的一句话",
                "提交",
                "测试函数后面的照算",
                "测试模块后面的照算",
                "还有 {n} 个",
                "默认浅色"
            ]
        );
    }

    /// 每一句话都要有英文：扫各个 crate 的源码，一句一句查。kuaid 按连接握手时的语言回话，也算。
    /// 新写了 `tr("…")` 没补英文，这个测试会把缺的列出来。
    #[test]
    fn 界面上的每句话都有英文() {
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        // 交叉编译的测试拿到别的电脑上跑，没有源码目录：查不了
        if !crates.is_dir() {
            return;
        }
        let (mut total, mut missing) = (0, Vec::new());
        // 每个包都扫（拆出新包也算上）
        let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir(crates)
            .unwrap()
            .flatten()
            .map(|entry| entry.path().join("src"))
            .filter(|src| src.is_dir())
            .collect();
        dirs.sort();
        assert!(dirs.len() >= 10, "只找到 {} 个包", dirs.len());
        for src in dirs {
            let mut files = Vec::new();
            rust_files(&src, &mut files);
            for file in files {
                let text = std::fs::read_to_string(&file).unwrap();
                for key in keys_in(&text) {
                    // 只有英文字母、符号的话不用翻
                    if key.is_ascii() {
                        continue;
                    }
                    total += 1;
                    if !super::has_english(&key) {
                        missing.push(format!("{}：{key:?}", file.display()));
                    }
                }
            }
        }
        assert!(total > 300, "只扫到 {total} 句，扫描的办法是不是失效了");
        missing.sort();
        missing.dedup();
        assert!(
            missing.is_empty(),
            "这 {} 句还没有英文，补到 crates/fr-core/locales/en.json：\n{}",
            missing.len(),
            missing.join("\n")
        );
    }

    /// 直接写出值的占位符（`{n}`）：`{n|file|files}` 只换词形、不写出数字。
    fn printed(text: &str) -> Vec<&str> {
        let mut found: Vec<&str> = text
            .split('{')
            .skip(1)
            .filter_map(|part| part.split_once('}').map(|(name, _)| name))
            .filter(|name| !name.contains('|'))
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    #[test]
    fn 译文里的占位符和原文一样() {
        for (zh, en) in super::english() {
            assert_eq!(placeholders(zh), placeholders(en), "原文：{zh}\n译文：{en}");
            // 原文写出了数字，译文只写单复数的话数字就没了（「Local · repositories」）
            assert_eq!(printed(zh), printed(en), "原文：{zh}\n译文：{en}");
            assert!(
                !en.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
                "译文里还有汉字：{en}"
            );
        }
    }

    #[test]
    fn 宏里同名的变量可以省掉等号() {
        let op = "拉取";
        assert_eq!(crate::tf!("{op}失败", op), "拉取失败");
        assert_eq!(crate::tf!("{op}失败：{n}", op, n = 1 + 1), "拉取失败：2");
        assert_eq!(crate::tf!("没有变量"), "没有变量");
    }
}
