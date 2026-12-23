//! 插件加的链接（清单 `[[link]]`）：照正则认出一段字，点了打开一个网址，或者交给插件做。终端
//! （[`crate::term_wrap::links_at`]）、对话和提交说明（[`crate::md_link`]）用同一份 [`Rules`]；和网址、
//! 路径撞上时谁先见 [`Target::rank`]。

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex};

use regex_lite::{Regex, RegexBuilder};

use crate::i18n::tr;
use crate::offers::{Offer, What};
use crate::term_link::Target;

/// 编译好的正则最多占多大：`(\w{1000}){1000}` 这样的不收
const SIZE: usize = 1 << 20;
/// 一段字比这长就不认了：压成一行的脚本，鼠标动一下就要从头认一遍
const LONGEST: usize = 32 << 10;
/// 一段字里最多认出这么多处
const MOST: usize = 500;
/// 记着最近这么多段字认出来的：画一行时每一格都要问一遍
const KEPT: usize = 8;
/// 建好的规则留着最近这么多份：几个会话各在各的仓库里
const BUILT_MAX: usize = 32;

/// 正则编译得过。
pub fn compile(pattern: &str) -> Result<Regex, String> {
    let built = RegexBuilder::new(pattern).size_limit(SIZE).build();
    let regex = built.map_err(|err| err.to_string())?;
    match regex.is_match("") {
        true => Err(tr("能匹配空文本").into()),
        false => Ok(regex),
    }
}

/// `url` 里写在花括号里的各样（`{base}`、`{1}`）。
pub fn holes(url: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = url;
    while let Some((_, tail)) = rest.split_once('{') {
        let Some((name, after)) = tail.split_once('}') else {
            break;
        };
        out.push(name);
        rest = after;
    }
    out
}

/// 把 `url` 里的 `{名字}` 换成 `value` 给的；没给的照原样留着。换进去的字里再有花括号的不接着换。
pub fn fill(url: &str, value: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(url.len() + 32);
    let mut rest = url;
    while let Some((head, tail)) = rest.split_once('{') {
        out.push_str(head);
        let Some((name, after)) = tail.split_once('}') else {
            out.push('{');
            rest = tail;
            continue;
        };
        match value(name) {
            Some(text) => out.push_str(&text),
            None => {
                out.push('{');
                out.push_str(name);
                out.push('}');
            }
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// 换进网址里的一段：字母、数字、`-._~/` 以外的写成 `%XX`。
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// 打得开的网址：http、https 的，写了主机名。
pub fn opens(url: &str) -> bool {
    let rest = (url.strip_prefix("https://")).or_else(|| url.strip_prefix("http://"));
    rest.is_some_and(|rest| !rest.is_empty() && !rest.starts_with(['/', '?', '#']))
        && !url.contains(|c: char| c.is_whitespace() || c.is_control())
}

/// 一条规则。
#[derive(Debug)]
struct Rule {
    /// `插件/编号`
    key: String,
    pattern: Regex,
    /// 空的点了交给插件
    url: String,
}

impl Rule {
    /// 这一处点了是什么；网址凑不齐（仓库没有网页、设置没填）时不算链接。
    fn target(&self, found: &regex_lite::Captures, web: &str) -> Option<Target> {
        let text = found.get(0)?.as_str();
        let url = match self.url.is_empty() {
            true => None,
            false => {
                let url = fill(&self.url, |name| match name {
                    "web" => (!web.is_empty()).then(|| web.trim_end_matches('/').to_string()),
                    at => {
                        let part = found.get(at.parse().ok()?);
                        Some(escaped(part.map_or("", |part| part.as_str())))
                    }
                });
                if url.contains(['{', '}']) || !opens(&url) {
                    return None;
                }
                Some(url)
            }
        };
        Some(Target::Rule {
            link: self.key.clone(),
            text: text.to_string(),
            url,
        })
    }
}

/// 认出来的一处：在那段字里的字节范围。
pub type Hit = (Range<usize>, Target);

/// 一处能用的规则：哪台主机、里面是哪家程序、仓库的网页在哪都定了。建一次留着用，克隆的共用一份。
#[derive(Debug, Clone, Default)]
pub struct Rules(Option<Arc<Inner>>);

#[derive(Debug)]
struct Inner {
    rules: Vec<Rule>,
    /// 仓库的网页地址（`{web}`）
    web: String,
    seen: Mutex<VecDeque<(String, Arc<[Hit]>)>>,
}

impl Rules {
    /// 一条也没有。
    pub fn none() -> &'static Rules {
        static NONE: Rules = Rules(None);
        &NONE
    }

    /// `offers` 里的链接。`program`：终端、对话里是哪家程序（编号），没有的（提交说明、别的命令）是空的，
    /// 写明了只在哪几家里认的就不算。`web`：仓库的网页地址（[`crate::hosting::Web::base`]），没有是空的。
    pub fn new<'a>(offers: impl IntoIterator<Item = &'a Offer>, program: &str, web: &str) -> Rules {
        let rule = |offer: &Offer| {
            let What::Link {
                pattern,
                url,
                programs,
            } = &offer.what
            else {
                return None;
            };
            let fits = programs.is_empty() || programs.iter().any(|one| one == program);
            fits.then_some(())?;
            Some(Rule {
                key: offer.key(),
                pattern: compile(pattern).ok()?,
                url: url.clone(),
            })
        };
        let rules: Vec<Rule> = offers.into_iter().filter_map(rule).collect();
        Rules((!rules.is_empty()).then(|| {
            Arc::new(Inner {
                rules,
                web: web.to_string(),
                seen: Mutex::default(),
            })
        }))
    }

    /// 主机 `host` 上的插件带来的，这一端上有的。没变过的给上次建好的那份，画一行问一次也不用重新编译。
    pub fn of(host: &str, program: &str, web: &str) -> Rules {
        /// 建好的：哪台主机、哪家程序、仓库的网页，和那时的清单
        type Built = ([String; 3], Vec<Offer>, Rules);
        static BUILT: Mutex<VecDeque<Built>> = Mutex::new(VecDeque::new());
        let offers = crate::offers::of(host, "link");
        if offers.is_empty() {
            return Rules::default();
        }
        let place = [host, program, web].map(str::to_string);
        let mut built = BUILT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, rules)) = (built.iter()).find(|one| one.0 == place && one.1 == offers) {
            return rules.clone();
        }
        let rules = Rules::new(&offers, program, web);
        built.retain(|one| one.0 != place);
        built.truncate(BUILT_MAX - 1);
        built.push_front((place, offers, rules.clone()));
        rules
    }

    /// 是不是同一份：建好以后没变过。
    pub fn same(&self, other: &Rules) -> bool {
        match (&self.0, &other.0) {
            (Some(one), Some(other)) => Arc::ptr_eq(one, other),
            (None, None) => true,
            _ => false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// `text` 里认出来的各处，按先后；两条规则叠在一起时先列的算。
    pub fn scan(&self, text: &str) -> Arc<[Hit]> {
        static NOTHING: LazyLock<Arc<[Hit]>> = LazyLock::new(|| Arc::new([]));
        let Some(inner) = (self.0.as_ref()).filter(|_| !text.is_empty() && text.len() <= LONGEST)
        else {
            return NOTHING.clone();
        };
        let mut seen = inner.seen.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, hits)) = seen.iter().find(|(kept, _)| kept == text) {
            return hits.clone();
        }
        let hits: Arc<[Hit]> = inner.find(text).into();
        seen.truncate(KEPT - 1);
        seen.push_front((text.to_string(), hits.clone()));
        hits
    }
}

impl Inner {
    fn find(&self, text: &str) -> Vec<Hit> {
        let mut hits: Vec<Hit> = Vec::new();
        for rule in &self.rules {
            for found in rule.pattern.captures_iter(text).take(MOST) {
                let Some(range) = found.get(0).map(|whole| whole.range()) else {
                    continue;
                };
                let taken = |hit: &Hit| hit.0.start < range.end && range.start < hit.0.end;
                if range.is_empty() || hits.iter().any(taken) {
                    continue;
                }
                if let Some(target) = rule.target(&found, &self.web) {
                    hits.push((range, target));
                }
            }
        }
        hits.sort_by_key(|hit| hit.0.start);
        hits
    }
}

/// 主机 `host` 上插件加的链接里，有没有哪条的网址要用仓库的网页首页（`{web}`）。
pub fn wants_web(host: &str) -> bool {
    (crate::offers::of(host, "link").iter())
        .any(|offer| matches!(&offer.what, What::Link { url, .. } if holes(url).contains(&"web")))
}

/// `text` 整段照 `pattern` 认得出时，各个括号里的字（第 1 个起；没用上的括号是空的）。点开的链接由各端报
/// 上来，kuaid 照规则再认一遍才交给插件：回复里能写出指向任何地方的 `kuai:` 链接。
pub fn groups(pattern: &str, text: &str) -> Option<Vec<String>> {
    let found = compile(pattern).ok()?.captures(text)?;
    (found.get(0)?.range() == (0..text.len())).then(|| {
        (found.iter().skip(1))
            .map(|part| part.map_or(String::new(), |part| part.as_str().to_string()))
            .collect()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 一条规则 `p/<编号>`。
    pub(crate) fn link(id: &str, pattern: &str, url: &str) -> Offer {
        Offer {
            plugin: "p".into(),
            id: id.into(),
            what: What::Link {
                pattern: pattern.into(),
                url: url.into(),
                programs: Vec::new(),
            },
            ..Offer::default()
        }
    }

    /// 工单、`#12` 两条。
    pub(crate) fn rules() -> Rules {
        let all = [
            link(
                "ticket",
                r"\b([A-Z][A-Z0-9]+-\d+)\b",
                "https://t.example/browse/{1}",
            ),
            link("issue", r"\B#(\d+)\b", "{web}/issues/{1}"),
        ];
        Rules::new(&all, "", "https://git.example/a/b/")
    }

    fn urls(rules: &Rules, text: &str) -> Vec<String> {
        (rules.scan(text).iter())
            .map(|(range, target)| match target {
                Target::Rule { url: Some(url), .. } => format!("{} {url}", &text[range.clone()]),
                other => format!("{} {other:?}", &text[range.clone()]),
            })
            .collect()
    }

    #[test]
    fn 照正则认出来_网址里换上括号里的字和仓库的网页() {
        assert_eq!(
            urls(&rules(), "修 #12、CORE-7 和 a#3"),
            [
                "#12 https://git.example/a/b/issues/12",
                "CORE-7 https://t.example/browse/CORE-7",
            ]
        );
        // 仓库没有网页：用到它的不算链接，别的照样
        let no_web = [link("issue", r"#(\d+)", "{web}/issues/{1}")];
        assert!(Rules::new(&no_web, "", "").scan("#12").is_empty());
    }

    #[test]
    fn 清单没变的给同一份_变了重新建() {
        let set = |offers: Vec<Offer>| {
            let hosted = crate::program::Hosted {
                offers,
                ..Default::default()
            };
            crate::program::hosted("规则", &hosted);
        };
        assert!(Rules::of("规则", "", "").is_empty());
        set(vec![link("a", "a+", "https://a.example/{0}")]);
        let one = Rules::of("规则", "claude", "https://git.example");
        assert!(one.same(&Rules::of("规则", "claude", "https://git.example")));
        assert!(!one.same(&Rules::of("规则", "codex", "https://git.example")));
        set(vec![link("a", "b+", "https://a.example/{0}")]);
        let two = Rules::of("规则", "claude", "https://git.example");
        assert!(!two.same(&one) && one.same(&one));
        assert_eq!(urls(&two, "aabb"), ["bb https://a.example/bb"]);
        set(Vec::new());
        assert!(Rules::of("规则", "claude", "https://git.example").is_empty());
    }

    #[test]
    fn 换进网址的字转义_不是网页的不算() {
        let one = |url: &str| Rules::new(&[link("x", r"<(.+?)>", url)], "", "");
        assert_eq!(
            urls(&one("https://a.example/?q={1}&all={0}"), "<b c/&#d>"),
            ["<b c/&#d> https://a.example/?q=b%20c/%26%23d&all=%3Cb%20c/%26%23d%3E"]
        );
        for bad in [
            "javascript:alert({1})",
            "file:///{1}",
            "/browse/{1}",
            "https:///{1}",
            "{base}/{1}",
        ] {
            assert!(one(bad).scan("<a>").is_empty(), "{bad}");
        }
    }

    #[test]
    fn 只在写明的程序里认_叠在一起时先列的算() {
        let mut only = link("x", "ab", "https://a.example/");
        let What::Link { programs, .. } = &mut only.what else {
            unreachable!()
        };
        programs.push("claude".into());
        let all = [only, link("y", "bc?", "")];
        assert_eq!(
            Rules::new(&all, "claude", "").scan("abc b")[..],
            [
                (
                    0..2,
                    Target::Rule {
                        link: "p/x".into(),
                        text: "ab".into(),
                        url: Some("https://a.example/".into()),
                    }
                ),
                (
                    4..5,
                    Target::Rule {
                        link: "p/y".into(),
                        text: "b".into(),
                        url: None,
                    }
                ),
            ]
        );
        assert_eq!(Rules::new(&all, "codex", "").scan("abc")[0].0, 1..3);
        assert_eq!(Rules::new(&all, "", "").scan("abc")[0].0, 1..3);
    }

    #[test]
    fn 写错的正则_太大的_认空字的都不收() {
        assert!(compile(r"\b[A-Z]+-\d+\b").is_ok());
        for bad in ["(", r"(\w{1000}){1000}", "a*", ""] {
            assert!(compile(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn 点开的照规则再认一遍_要整段对得上() {
        let pattern = r"\b([A-Z]+)-(\d+)(x)?\b";
        assert_eq!(groups(pattern, "AB-12").unwrap(), ["AB", "12", ""]);
        assert!(groups(pattern, "AB-12 --output=x").is_none());
        assert!(groups(pattern, "").is_none());
    }

    #[test]
    fn 认很长的一段字也不慢() {
        let text = "x".repeat(LONGEST);
        let slow = [
            link("a", r"(x+x+)+y", ""),
            link("b", r"\b([A-Z]+-\d+)\b", ""),
        ];
        let start = std::time::Instant::now();
        assert!(Rules::new(&slow, "", "").scan(&text).is_empty());
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
        assert!(Rules::new(&slow, "", "").scan(&(text + " AB-1")).is_empty());
    }
}
