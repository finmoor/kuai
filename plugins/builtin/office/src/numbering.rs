//! Word 的自动编号：照编号表（`word/numbering.xml`）一段段往下数，写出每一段前面的字（「一、」「2.1」「•」）。
//! 网页自己的列表只认几种编号、标题上的编号也接不上，所以算好写成字。

use std::collections::{HashMap, HashSet};

use crate::pack::{all, attr, kid, kids, parse};

/// 一共几级
const LEVELS: usize = 9;
/// 编号表里最多看这么多个
const NUMS_MAX: usize = 10_000;

#[derive(Default)]
pub struct Numbering {
    /// 抽象编号 → 各级
    kinds: HashMap<String, Vec<Level>>,
    /// `numId` → 用哪个抽象编号、哪几级另外从几起
    nums: HashMap<String, (String, Vec<(usize, u32)>)>,
}

#[derive(Clone, Default)]
struct Level {
    start: u32,
    format: String,
    /// `%1.%2`：`%n` 换成第 n 级的号
    text: String,
    /// 上面各级也写成 1、2、3
    legal: bool,
    /// 上一级变了也接着数
    keeps: bool,
    /// 用这一级的段落样式
    style: String,
}

/// 数到哪了。
#[derive(Default)]
pub struct Counters {
    /// 抽象编号 → 各级现在的号；还没数过的是 None
    at: HashMap<String, [Option<u32>; LEVELS]>,
    seen: HashSet<String>,
}

impl Numbering {
    pub fn parse(text: &str) -> Numbering {
        let mut out = Numbering::default();
        let Ok(doc) = parse(text) else {
            return out;
        };
        // 借用别处样式的：样式的名字 → 抽象编号
        let (mut named, mut borrows) = (HashMap::new(), Vec::new());
        for one in all(doc.root(), "abstractNum").take(NUMS_MAX) {
            let Some(id) = attr(&one, "abstractNumId") else {
                continue;
            };
            let value = |name: &'static str| kid(one, name).and_then(|node| attr(&node, "val"));
            if let Some(name) = value("styleLink") {
                named.insert(name, id);
            }
            if let Some(name) = value("numStyleLink") {
                borrows.push((id, name));
            }
            let mut levels = vec![Level::default(); LEVELS];
            for level in kids(one, "lvl") {
                let at = attr(&level, "ilvl").and_then(|at| at.parse::<usize>().ok());
                let Some(slot) = at.and_then(|at| levels.get_mut(at)) else {
                    continue;
                };
                let value =
                    |name: &'static str| kid(level, name).and_then(|node| attr(&node, "val"));
                *slot = Level {
                    start: value("start")
                        .and_then(|start| start.parse().ok())
                        .unwrap_or(0),
                    format: value("numFmt").unwrap_or("decimal").to_string(),
                    text: value("lvlText")
                        .unwrap_or_default()
                        .chars()
                        .take(100)
                        .collect(),
                    legal: kid(level, "isLgl")
                        .is_some_and(|flag| !matches!(attr(&flag, "val"), Some("0" | "false"))),
                    keeps: value("lvlRestart") == Some("0"),
                    style: value("pStyle").unwrap_or_default().to_string(),
                };
            }
            out.kinds.insert(id.to_string(), levels);
        }
        for (id, name) in borrows {
            if let Some(levels) = named
                .get(name)
                .and_then(|from| out.kinds.get(*from))
                .cloned()
            {
                out.kinds.insert(id.to_string(), levels);
            }
        }
        for num in all(doc.root(), "num").take(NUMS_MAX) {
            let kind = kid(num, "abstractNumId").and_then(|kind| attr(&kind, "val"));
            let (Some(id), Some(kind)) = (attr(&num, "numId"), kind) else {
                continue;
            };
            let starts = kids(num, "lvlOverride")
                .filter_map(|one| {
                    let level = attr(&one, "ilvl")?.parse::<usize>().ok()?;
                    let start = attr(&kid(one, "startOverride")?, "val")?.parse().ok()?;
                    (level < LEVELS).then_some((level, start))
                })
                .collect();
            out.nums.insert(id.to_string(), (kind.to_string(), starts));
        }
        out
    }

    /// 样式 `style` 用编号 `num` 的第几级：样式里没写级别时看编号表。
    pub fn level_of(&self, num: &str, style: &str) -> usize {
        let levels = self
            .nums
            .get(num)
            .and_then(|(kind, _)| self.kinds.get(kind));
        let found = levels.and_then(|levels| {
            levels
                .iter()
                .position(|level| !style.is_empty() && level.style == style)
        });
        found.unwrap_or(0)
    }

    /// 编号 `num` 的第 `level` 级（从 0 起）又来一段：前面写什么。没有这个编号、不写号的是 None。
    pub fn next(&self, counters: &mut Counters, num: &str, level: usize) -> Option<String> {
        let (kind, starts) = self.nums.get(num)?;
        let levels = self.kinds.get(kind)?;
        let level = level.min(LEVELS - 1);
        let fresh = counters.seen.insert(num.to_string());
        let at = counters.at.entry(kind.clone()).or_default();
        if fresh {
            for (level, _) in starts {
                at[*level] = None;
            }
        }
        let start = |level: usize| {
            let own = starts.iter().find(|(at, _)| *at == level);
            own.map_or(levels[level].start, |(_, start)| *start)
        };
        at[level] = Some(at[level].map_or(start(level), |now| now.saturating_add(1)));
        for (deeper, now) in at.iter_mut().enumerate().skip(level + 1) {
            if !levels[deeper].keeps {
                *now = None;
            }
        }
        let one = &levels[level];
        if one.format == "bullet" {
            return one.text.chars().next().map(|ch| bullet(ch).to_string());
        }
        let (mut out, mut chars) = (String::new(), one.text.chars().peekable());
        while let Some(ch) = chars.next() {
            let digit = chars.peek().and_then(|next| next.to_digit(10));
            match digit.filter(|digit| ch == '%' && (1..=LEVELS as u32).contains(digit)) {
                Some(digit) => {
                    chars.next();
                    let which = digit as usize - 1;
                    let format = match one.legal {
                        true => "decimal",
                        false => &levels[which].format,
                    };
                    out.push_str(&counted(format, at[which].unwrap_or_else(|| start(which))));
                }
                None => out.push(ch),
            }
        }
        let out = out.trim().to_string();
        (!out.is_empty()).then_some(out)
    }
}

/// 项目符号：Symbol、Wingdings 字体里的换成一般的字。
fn bullet(ch: char) -> char {
    match ch as u32 {
        0xE000..=0xF8FF => symbol(ch as u32).unwrap_or('•'),
        _ => ch,
    }
}

/// Symbol、Wingdings 字体里常见的几个是什么字。
pub fn symbol(code: u32) -> Option<char> {
    Some(match code & 0xFF {
        0xB7 => '•',
        0xA7 => '▪',
        0x6C => '●',
        0x6E => '■',
        0x71 | 0x6F | 0xA8 | 0xA3 => '□',
        0x75 => '◆',
        0x76 => '❖',
        0xD8 => '➢',
        0xE0 => '→',
        0xFC | 0x50 => '✓',
        0xFB | 0x4F => '✗',
        0xFE | 0x52 => '☑',
        _ => return None,
    })
}

/// 第 `n` 个写成什么。不认得的写法用 1、2、3。
fn counted(format: &str, n: u32) -> String {
    let from = |list: &str| {
        let at = (n as usize).checked_sub(1)?;
        list.chars().nth(at).map(String::from)
    };
    let known = match format {
        "none" => Some(String::new()),
        "decimalZero" => Some(format!("{n:02}")),
        "lowerLetter" => letters(n, b'a'),
        "upperLetter" => letters(n, b'A'),
        "upperRoman" => roman(n),
        "lowerRoman" => roman(n).map(|text| text.to_lowercase()),
        "chineseCounting"
        | "chineseCountingThousand"
        | "japaneseCounting"
        | "taiwaneseCounting"
        | "taiwaneseCountingThousand"
        | "ideographDigital" => chinese(n, "零一二三四五六七八九", "十百千"),
        "chineseLegalSimplified" => chinese(n, "零壹贰叁肆伍陆柒捌玖", "拾佰仟"),
        "ideographLegalTraditional" => chinese(n, "零壹貳參肆伍陸柒捌玖", "拾佰仟"),
        "ideographTraditional" => from("甲乙丙丁戊己庚辛壬癸"),
        "ideographZodiac" => from("子丑寅卯辰巳午未申酉戌亥"),
        "decimalEnclosedCircle" | "decimalEnclosedCircleChinese" => from("①②③④⑤⑥⑦⑧⑨⑩⑪⑫⑬⑭⑮⑯⑰⑱⑲⑳"),
        "decimalEnclosedParen" => from("⑴⑵⑶⑷⑸⑹⑺⑻⑼⑽⑾⑿⒀⒁⒂⒃⒄⒅⒆⒇"),
        "decimalEnclosedFullstop" => from("⒈⒉⒊⒋⒌⒍⒎⒏⒐⒑⒒⒓⒔⒕⒖⒗⒘⒙⒚⒛"),
        _ => None,
    };
    known.unwrap_or_else(|| n.to_string())
}

/// a、b……z、aa、bb。
fn letters(n: u32, first: u8) -> Option<String> {
    let at = n.checked_sub(1)?;
    let ch = char::from(first + (at % 26) as u8);
    // 正经的文件数不到这么多
    (at < 26 * 20).then(|| ch.to_string().repeat(at as usize / 26 + 1))
}

fn roman(n: u32) -> Option<String> {
    let (mut left, mut out) = (n, String::new());
    if !(1..4000).contains(&n) {
        return None;
    }
    for (value, text) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while left >= value {
            left -= value;
            out.push_str(text);
        }
    }
    Some(out)
}

/// 一、二……十一、二十、一百零一。
fn chinese(n: u32, digits: &str, units: &str) -> Option<String> {
    if n >= 10_000 {
        return None;
    }
    let digits: Vec<char> = digits.chars().collect();
    let units: Vec<char> = units.chars().collect();
    let (mut out, mut gap) = (String::new(), false);
    for power in (0..4u32).rev() {
        let digit = (n / 10u32.pow(power) % 10) as usize;
        if digit == 0 {
            gap = !out.is_empty();
            continue;
        }
        if std::mem::take(&mut gap) {
            out.push(digits[0]);
        }
        // 十几前面不写一
        if !(n < 20 && power == 1 && digits[1] == '一') {
            out.push(digits[digit]);
        }
        if power > 0 {
            out.push(units[power as usize - 1]);
        }
    }
    Some(match out.is_empty() {
        true => digits[0].to_string(),
        false => out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 各种写法() {
        for (format, n, want) in [
            ("decimal", 12, "12"),
            ("decimalZero", 3, "03"),
            ("lowerLetter", 28, "bb"),
            ("upperRoman", 1994, "MCMXCIV"),
            ("lowerRoman", 4, "iv"),
            ("chineseCounting", 10, "十"),
            ("chineseCounting", 12, "十二"),
            ("chineseCounting", 20, "二十"),
            ("chineseCounting", 101, "一百零一"),
            ("chineseCounting", 1010, "一千零一十"),
            ("chineseCounting", 0, "零"),
            ("chineseLegalSimplified", 15, "壹拾伍"),
            ("ideographTraditional", 3, "丙"),
            ("decimalEnclosedCircle", 11, "⑪"),
            ("decimalEnclosedCircle", 21, "21"),
            ("upperRoman", 0, "0"),
            ("lowerLetter", u32::MAX, "4294967295"),
            ("没见过的", 5, "5"),
        ] {
            assert_eq!(counted(format, n), want, "{format} {n}");
        }
    }

    #[test]
    fn 多级的接着数_上一级变了从头来() {
        let level = |at: usize, format: &str, text: &str, more: &str| {
            format!(
                r#"<w:lvl w:ilvl="{at}"><w:start w:val="1"/><w:numFmt w:val="{format}"/><w:lvlText w:val="{text}"/>{more}</w:lvl>"#
            )
        };
        let text = format!(
            r#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="7">{}{}{}</w:abstractNum>
                <w:abstractNum w:abstractNumId="8">{}</w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="7"/></w:num>
                <w:num w:numId="2"><w:abstractNumId w:val="7"/>
                    <w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>
                <w:num w:numId="3"><w:abstractNumId w:val="8"/></w:num></w:numbering>"#,
            level(0, "chineseCounting", "第%1章", r#"<w:pStyle w:val="1"/>"#),
            level(1, "decimal", "%1.%2", r#"<w:isLgl/><w:pStyle w:val="2"/>"#),
            level(2, "lowerLetter", "(%3)", ""),
            level(0, "bullet", "\u{F0B7}", ""),
        );
        let numbering = Numbering::parse(&text);
        let mut counters = Counters::default();
        let mut next = |num: &str, level| {
            numbering
                .next(&mut counters, num, level)
                .unwrap_or_default()
        };
        assert_eq!(next("1", 0), "第一章");
        assert_eq!((next("1", 1), next("1", 1)), ("1.1".into(), "1.2".into()));
        assert_eq!((next("1", 2), next("1", 2)), ("(a)".into(), "(b)".into()));
        assert_eq!(
            (next("1", 0), next("1", 1)),
            ("第二章".into(), "2.1".into())
        );
        // 同一套编号的另一个：写了从 5 起，别的接着
        assert_eq!(
            (next("2", 0), next("2", 0)),
            ("第五章".into(), "第六章".into())
        );
        assert_eq!((next("3", 0), next("9", 0)), ("•".into(), String::new()));
        assert_eq!(
            (numbering.level_of("1", "2"), numbering.level_of("1", "x")),
            (1, 0)
        );
    }
}
