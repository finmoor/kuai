//! 数字格式：照格式码（`"¥"#,##0.00;[Red]-0.0%`）把数写成 Excel 里显示的字。
//!
//! 认的：几段（正、负、零、文字，或 `[>=100]` 这样的条件）、占位（`0`、`#`、`?`）、千分位和按千缩小、百分比、
//! 科学记数、分数、日期时间和时长、照写的字、货币（`[$¥-804]`）、颜色。认不出的不套，照原来的数显示。
//! 照格子宽度重复填的（`*`）不要；`[DBNum1]`（中文数字）不换，照阿拉伯数字写。

/// 比这长的不认（Excel 自己最多 255 个字）
const CODE_MAX: usize = 1000;

/// 解好的一个格式。
#[derive(Debug, Clone, PartialEq)]
pub struct NumFmt {
    /// 数用的各段
    sections: Vec<Section>,
    /// 文字用的
    text: Option<Section>,
}

/// 套好的字，和格式里写的颜色（`#rrggbb`，没写是空的）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    pub text: String,
    pub color: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Section {
    when: Option<(Op, f64)>,
    color: String,
    parts: Vec<Part>,
    /// 名字用中文写（`[$-804]`）
    chinese: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Less,
    AtMost,
    Equal,
    Not,
    AtLeast,
    More,
}

#[derive(Debug, Clone, PartialEq)]
enum Part {
    /// 照写的字
    Lit(String),
    /// `0`、`#`、`?`
    Digit(char),
    Point,
    Comma,
    Percent,
    /// `E+`（总带正负号）、`E-`
    Exp(bool),
    Slash,
    General,
    /// `@`
    Text,
    Date(Date),
}

/// 日期、时间的一截；数是写了几个字母。
#[derive(Debug, Clone, Copy, PartialEq)]
enum Date {
    Year(usize),
    Month(usize),
    Day(usize),
    /// `aaa`、`aaaa`：中文的星期
    Weekday(usize),
    Hour(usize),
    Minute(usize),
    Second(usize),
    /// 秒后面的小数
    Fraction(usize),
    /// 0 是 `AM/PM`，1 是 `A/P`，2 是 `上午/下午`
    Half(u8),
    /// 过了多久：`[h]`、`[m]`、`[s]`
    Elapsed(char, usize),
}

/// 内置的格式：编号 → 格式码。日期的写法各地区不一样：中文照 Excel 中文版，别的用不会认错的 `yyyy-mm-dd`。
pub fn builtin(id: u32, chinese: bool) -> Option<&'static str> {
    Some(match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 => "$#,##0_);($#,##0)",
        6 => "$#,##0_);[Red]($#,##0)",
        7 => "$#,##0.00_);($#,##0.00)",
        8 => "$#,##0.00_);[Red]($#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 if chinese => "yyyy/m/d",
        14 => "yyyy-mm-dd",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 if chinese => "yyyy/m/d h:mm",
        22 => "yyyy-mm-dd h:mm",
        27 | 36 | 50 | 52 | 57 => "yyyy\"年\"m\"月\"",
        28 | 29 | 51 | 53 | 54 | 58 => "m\"月\"d\"日\"",
        30 => "m-d-yy",
        31 => "yyyy\"年\"m\"月\"d\"日\"",
        32 => "h\"时\"mm\"分\"",
        33 => "h\"时\"mm\"分\"ss\"秒\"",
        34 | 55 => "上午/下午h\"时\"mm\"分\"",
        35 | 56 => "上午/下午h\"时\"mm\"分\"ss\"秒\"",
        37 => "#,##0_);(#,##0)",
        38 => "#,##0_);[Red](#,##0)",
        39 => "#,##0.00_);(#,##0.00)",
        40 => "#,##0.00_);[Red](#,##0.00)",
        41 => "_(* #,##0_);_(* \\(#,##0\\);_(* \"-\"_);_(@_)",
        42 => "_($* #,##0_);_($* \\(#,##0\\);_($* \"-\"_);_(@_)",
        43 => "_(* #,##0.00_);_(* \\(#,##0.00\\);_(* \"-\"??_);_(@_)",
        44 => "_($* #,##0.00_);_($* \\(#,##0.00\\);_($* \"-\"??_);_(@_)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

/// 颜色表的头 64 个（`[Color 3]`、`indexed="10"`）。
pub const PALETTE: [&str; 64] = [
    "000000", "ffffff", "ff0000", "00ff00", "0000ff", "ffff00", "ff00ff", "00ffff", "000000",
    "ffffff", "ff0000", "00ff00", "0000ff", "ffff00", "ff00ff", "00ffff", "800000", "008000",
    "000080", "808000", "800080", "008080", "c0c0c0", "808080", "9999ff", "993366", "ffffcc",
    "ccffff", "660066", "ff8080", "0066cc", "ccccff", "000080", "ff00ff", "ffff00", "00ffff",
    "800080", "800000", "008080", "0000ff", "00ccff", "ccffff", "ccffcc", "ffff99", "99ccff",
    "ff99cc", "cc99ff", "ffcc99", "3366ff", "33cccc", "99cc00", "ffcc00", "ff9900", "ff6600",
    "666699", "969696", "003366", "339966", "003300", "333300", "993300", "993366", "333399",
    "333333",
];

impl NumFmt {
    /// 解一个格式码；「常规」、认不出的是 None。
    pub fn parse(code: &str) -> Option<NumFmt> {
        let code = code.trim();
        if code.is_empty() || code.len() > CODE_MAX || code.eq_ignore_ascii_case("general") {
            return None;
        }
        let mut sections: Vec<Section> = split(code).map(section).collect::<Option<_>>()?;
        // 末尾带 `@` 的那段是给文字的；第四段总是
        let last = sections.last()?;
        let is_text = sections.len() >= 4 || last.parts.contains(&Part::Text);
        let text = is_text.then(|| sections.pop()).flatten();
        sections.truncate(3);
        Some(NumFmt { sections, text })
    }

    /// 是不是日期、时间。
    pub fn is_date(&self) -> bool {
        (self.sections.first()).is_some_and(Section::is_date)
    }

    /// 一个数显示成什么。`late`：日期从 1904 年起算。
    pub fn number(&self, value: f64, late: bool) -> Option<Shown> {
        if !value.is_finite() {
            return None;
        }
        let (section, positive) = self.pick(value)?;
        let sign = if value < 0.0 && !positive { "-" } else { "" };
        let body = match section.is_date() {
            true if value < 0.0 => return None,
            true => section.date(value, late)?,
            false => section.number(value.abs())?,
        };
        Some(Shown {
            text: format!("{sign}{body}").trim().to_string(),
            color: section.color.clone(),
        })
    }

    /// 一段文字显示成什么；格式里没有给文字的那段是 None。
    pub fn text(&self, text: &str) -> Option<Shown> {
        let section = self.text.as_ref()?;
        let mut out = String::new();
        for part in &section.parts {
            match part {
                Part::Lit(lit) => out.push_str(lit),
                Part::Text => out.push_str(text),
                _ => {}
            }
        }
        // 只有 `@`、两边只有空白的和原来一样
        Some(Shown {
            text: match out.trim() == text.trim() {
                true => text.to_string(),
                false => out.trim().to_string(),
            },
            color: section.color.clone(),
        })
    }

    /// 用哪一段；第二项：这一段只管负数，负号由它自己写。
    fn pick(&self, value: f64) -> Option<(&Section, bool)> {
        let count = self.sections.len();
        if self.sections.iter().all(|one| one.when.is_none()) {
            let at = match count {
                0 => return None,
                1 => 0,
                2 => usize::from(value < 0.0),
                _ if value > 0.0 => 0,
                _ if value < 0.0 => 1,
                _ => 2,
            };
            return Some((&self.sections[at], at == 1));
        }
        for (at, one) in self.sections.iter().enumerate() {
            let fits = match one.when {
                Some((op, bound)) => match op {
                    Op::Less => value < bound,
                    Op::AtMost => value <= bound,
                    Op::Equal => value == bound,
                    Op::Not => value != bound,
                    Op::AtLeast => value >= bound,
                    Op::More => value > bound,
                },
                None => at + 1 == count || (at == 0) == (value > 0.0),
            };
            if fits {
                let below =
                    matches!(one.when, Some((Op::Less | Op::AtMost, bound)) if bound <= 0.0);
                return Some((one, below));
            }
        }
        None
    }
}

/// 照 `;` 分成几段；引号、方括号里的和 `\` 后面的不算。
fn split(code: &str) -> impl Iterator<Item = &str> {
    let (mut cuts, mut quoted, mut bracket, mut skip) = (vec![0], false, false, false);
    for (at, ch) in code.char_indices() {
        if std::mem::take(&mut skip) {
            continue;
        }
        match ch {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '\\' | '_' | '*' => skip = true,
            '[' => bracket = true,
            ']' => bracket = false,
            ';' if !bracket => cuts.push(at + 1),
            _ => {}
        }
    }
    cuts.push(code.len() + 1);
    let pairs: Vec<(usize, usize)> = cuts.windows(2).map(|pair| (pair[0], pair[1] - 1)).collect();
    pairs.into_iter().map(|(from, to)| &code[from..to])
}

/// 解一段。
fn section(code: &str) -> Option<Section> {
    let mut out = Section::default();
    let mut rest = code;
    let lit = |parts: &mut Vec<Part>, text: &str| match parts.last_mut() {
        Some(Part::Lit(last)) => last.push_str(text),
        _ => parts.push(Part::Lit(text.to_string())),
    };
    while let Some(ch) = rest.chars().next() {
        let after = &rest[ch.len_utf8()..];
        // 照写的
        if let Some(inside) = rest.strip_prefix('"') {
            let end = inside.find('"').unwrap_or(inside.len());
            lit(&mut out.parts, &inside[..end]);
            rest = inside.get(end + 1..).unwrap_or_default();
            continue;
        }
        if let Some(inside) = rest.strip_prefix('[') {
            let end = inside.find(']')?;
            bracket(&inside[..end], &mut out)?;
            rest = &inside[end + 1..];
            continue;
        }
        if matches!(ch, '\\' | '_' | '*') {
            let next = after.chars().next();
            match ch {
                '\\' => lit(&mut out.parts, &next.map(String::from).unwrap_or_default()),
                // 和后面那个字一样宽的空白
                '_' => lit(&mut out.parts, " "),
                _ => {}
            }
            rest = &after[next.map_or(0, char::len_utf8)..];
            continue;
        }
        let starts = |word: &str| {
            (rest.get(..word.len())).is_some_and(|head| head.eq_ignore_ascii_case(word))
        };
        let words = [
            ("General", Part::General),
            ("G/通用格式", Part::General),
            ("AM/PM", Part::Date(Date::Half(0))),
            ("A/P", Part::Date(Date::Half(1))),
            ("上午/下午", Part::Date(Date::Half(2))),
            ("E+", Part::Exp(true)),
            ("E-", Part::Exp(false)),
        ];
        if let Some((word, part)) = words.into_iter().find(|(word, _)| starts(word)) {
            out.parts.push(part);
            rest = &rest[word.len()..];
            continue;
        }
        let lower = ch.to_ascii_lowercase();
        let run = (rest.chars())
            .take_while(|one| one.to_ascii_lowercase() == lower)
            .count();
        let date = match lower {
            'y' | 'e' => Some(Date::Year(if lower == 'e' { 4 } else { run })),
            'm' => Some(Date::Month(run)),
            'd' => Some(Date::Day(run)),
            'a' if run >= 3 => Some(Date::Weekday(run)),
            'h' => Some(Date::Hour(run)),
            's' => Some(Date::Second(run)),
            _ => None,
        };
        if let Some(date) = date {
            out.parts.push(Part::Date(date));
            rest = &rest[run..];
            continue;
        }
        match ch {
            '0' | '#' | '?' => out.parts.push(Part::Digit(ch)),
            '.' => out.parts.push(Part::Point),
            ',' => out.parts.push(Part::Comma),
            '%' => out.parts.push(Part::Percent),
            '/' => out.parts.push(Part::Slash),
            '@' => out.parts.push(Part::Text),
            _ => lit(&mut out.parts, ch.encode_utf8(&mut [0; 4])),
        }
        rest = after;
    }
    if out.is_date() {
        out.settle_date();
    }
    Some(out)
}

/// 方括号里的：颜色、条件、货币和地区、时长；别的（`DBNum1`）不管。
fn bracket(inside: &str, out: &mut Section) -> Option<()> {
    let lower = inside.to_ascii_lowercase();
    let first = lower.chars().next()?;
    if matches!(first, 'h' | 'm' | 's') && lower.chars().all(|ch| ch == first) {
        out.parts
            .push(Part::Date(Date::Elapsed(first, lower.len())));
        return Some(());
    }
    if matches!(first, '<' | '>' | '=') {
        let (op, value) = if let Some(value) = lower.strip_prefix("<=") {
            (Op::AtMost, value)
        } else if let Some(value) = lower.strip_prefix(">=") {
            (Op::AtLeast, value)
        } else if let Some(value) = lower.strip_prefix("<>") {
            (Op::Not, value)
        } else {
            let op = match first {
                '<' => Op::Less,
                '>' => Op::More,
                _ => Op::Equal,
            };
            (op, &lower[1..])
        };
        out.when = Some((op, value.trim().parse().ok()?));
        return Some(());
    }
    if let Some(money) = inside.strip_prefix('$') {
        let (sign, region) = money.split_once('-').unwrap_or((money, ""));
        if !sign.is_empty() {
            out.parts.push(Part::Lit(sign.to_string()));
        }
        // 系统的长日期、时间：没有别的可照，用通常的写法
        match region.to_ascii_lowercase().as_str() {
            "f800" | "f400" => {}
            region => {
                let id = u32::from_str_radix(region, 16).unwrap_or(0);
                // 低十位是语言，4 是中文
                out.chinese = id & 0x3FF == 4;
            }
        }
        return Some(());
    }
    let named = match lower.as_str() {
        "black" => "000000",
        "white" => "ffffff",
        "red" => "ff0000",
        "green" => "00ff00",
        "blue" => "0000ff",
        "yellow" => "ffff00",
        "magenta" => "ff00ff",
        "cyan" => "00ffff",
        other => {
            let number = other
                .strip_prefix("color")
                .and_then(|n| n.trim().parse::<usize>().ok());
            match number.filter(|n| (1..=56).contains(n)) {
                Some(n) => PALETTE[n + 7],
                None => return Some(()),
            }
        }
    };
    if named != "000000" {
        out.color = format!("#{named}");
    }
    Some(())
}

impl Section {
    fn is_date(&self) -> bool {
        self.parts.iter().any(|part| matches!(part, Part::Date(_)))
    }

    /// 日期里：`m` 紧跟着时、后面是秒的是分；秒后面的 `.000` 是小数；`,`、`/`、`.` 照写。
    fn settle_date(&mut self) {
        let mut parts: Vec<Part> = Vec::new();
        let mut old = std::mem::take(&mut self.parts).into_iter().peekable();
        while let Some(part) = old.next() {
            let after_second = || {
                (parts.iter().rev())
                    .find_map(|one| match one {
                        Part::Date(date) => Some(*date),
                        _ => None,
                    })
                    .is_some_and(|date| matches!(date, Date::Second(_) | Date::Elapsed('s', _)))
            };
            let sign = |ch: &str| Part::Lit(ch.to_string());
            let part = match part {
                Part::Point if matches!(old.peek(), Some(Part::Digit('0'))) && after_second() => {
                    let mut count = 0;
                    while old.next_if(|one| *one == Part::Digit('0')).is_some() {
                        count += 1;
                    }
                    Part::Date(Date::Fraction(count))
                }
                Part::Point => sign("."),
                Part::Comma => sign(","),
                Part::Slash => sign("/"),
                Part::Percent => sign("%"),
                Part::Digit(ch) => sign(ch.encode_utf8(&mut [0; 4])),
                // `e` 后面碰巧跟着正负号的
                Part::Exp(_) => Part::Date(Date::Year(4)),
                other => other,
            };
            parts.push(part);
        }
        let dates: Vec<(usize, Date)> = (parts.iter().enumerate())
            .filter_map(|(at, part)| match part {
                Part::Date(date) => Some((at, *date)),
                _ => None,
            })
            .collect();
        for (index, (at, date)) in dates.iter().enumerate() {
            let Date::Month(count @ 1..=2) = *date else {
                continue;
            };
            let before = index.checked_sub(1).map(|index| dates[index].1);
            let next = dates.get(index + 1).map(|one| one.1);
            let minute = matches!(before, Some(Date::Hour(_) | Date::Elapsed('h', _)))
                || matches!(next, Some(Date::Second(_) | Date::Elapsed('s', _)));
            if minute {
                parts[*at] = Part::Date(Date::Minute(count));
            }
        }
        self.parts = parts;
    }

    fn date(&self, value: f64, late: bool) -> Option<String> {
        let places = (self.parts.iter())
            .find_map(|part| match part {
                Part::Date(Date::Fraction(count)) => Some((*count).min(3) as u32),
                _ => None,
            })
            .unwrap_or(0);
        let unit = 10u64.pow(places);
        // 9999 年以后的 Excel 自己也不显示
        if value >= 2_958_466.0 {
            return None;
        }
        // 先照显示到哪一位取整，进位进到天
        let ticks = (value * 86_400.0 * unit as f64).round() as u64;
        let (seconds, fraction) = (ticks / unit, ticks % unit);
        let (days, clock) = ((seconds / 86_400) as i64, seconds % 86_400);
        let (hour, minute, second) = (clock / 3600, clock / 60 % 60, clock % 60);
        let serial = days + if late { 1462 } else { 0 };
        // 序号 60 是 Excel 以为有的 1900-02-29；0 写成 1900-01-00
        let (year, month, day) = match serial {
            0 => (1900, 1, 0),
            60 => (1900, 2, 29),
            _ => crate::xlsx::civil(serial - i64::from(serial > 60) - 25_568),
        };
        let weekday = (serial - 1).rem_euclid(7) as usize;
        let halves = |part: &Part| matches!(part, Part::Date(Date::Half(_)));
        let hour12 = match (self.parts.iter().any(halves), hour % 12) {
            (false, _) => hour,
            (true, 0) => 12,
            (true, hour) => hour,
        };
        let mut out = String::new();
        let pad = |value: u64, count: usize| match count {
            1 => value.to_string(),
            _ => format!("{value:02}"),
        };
        for part in &self.parts {
            let date = match part {
                Part::Lit(text) => {
                    out.push_str(text);
                    continue;
                }
                Part::Date(date) => *date,
                _ => continue,
            };
            let text = match date {
                Date::Year(1..=2) => format!("{:02}", year % 100),
                Date::Year(_) => format!("{year:04}"),
                Date::Month(count @ 1..=2) => pad(month as u64, count),
                Date::Month(count) => month_name(month as usize, count, self.chinese),
                Date::Day(count @ 1..=2) => pad(day as u64, count),
                Date::Day(count) => day_name(weekday, count, self.chinese),
                Date::Weekday(3) => DAYS_ZH[weekday].to_string(),
                Date::Weekday(_) => format!("星期{}", DAYS_ZH[weekday]),
                Date::Hour(count) => pad(hour12, count),
                Date::Minute(count) => pad(minute, count),
                Date::Second(count) => pad(second, count),
                Date::Fraction(count) => {
                    let digits = format!("{fraction:0width$}", width = places as usize);
                    format!(".{digits:0<count$}")
                }
                Date::Half(0) => if hour < 12 { "AM" } else { "PM" }.to_string(),
                Date::Half(1) => if hour < 12 { "A" } else { "P" }.to_string(),
                Date::Half(_) => if hour < 12 { "上午" } else { "下午" }.to_string(),
                Date::Elapsed(unit, count) => {
                    let whole = match unit {
                        'h' => seconds / 3600,
                        'm' => seconds / 60,
                        _ => seconds,
                    };
                    format!("{whole:0count$}")
                }
            };
            out.push_str(&text);
        }
        Some(out)
    }

    /// 不是日期的：`value` 不是负的。
    fn number(&self, value: f64) -> Option<String> {
        if self.parts.contains(&Part::General) {
            return Some(self.around(&crate::xlsx::number_text(value)));
        }
        let mut number = Decimal::of(value);
        for part in &self.parts {
            if *part == Part::Percent {
                number.point += 2;
            }
        }
        if let Some(at) = self.parts.iter().position(|part| *part == Part::Slash) {
            return self.fraction(value, at);
        }
        if let Some(at) = (self.parts.iter()).position(|part| matches!(part, Part::Exp(_))) {
            return Some(self.exponent(number, at));
        }
        Some(fixed(&self.parts, number))
    }

    /// 「常规」两边还有照写的字。
    fn around(&self, text: &str) -> String {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                Part::Lit(lit) => out.push_str(lit),
                Part::General => out.push_str(text),
                Part::Percent => out.push('%'),
                _ => {}
            }
        }
        out
    }

    /// 科学记数：`at` 是 `E+` 在第几个。
    fn exponent(&self, mut number: Decimal, at: usize) -> String {
        let (head, tail) = (&self.parts[..at], &self.parts[at + 1..]);
        let whole = (head.iter())
            .take_while(|part| **part != Part::Point)
            .filter(|part| matches!(part, Part::Digit(_)))
            .count()
            .max(1) as i32;
        let places = places(head);
        let mut power = 0;
        if !number.digits.is_empty() {
            // 整数部分占几位就是几的倍数（工程记数）
            power = (number.point - 1).div_euclid(whole) * whole;
            number.point -= power;
            number.round(places);
            // 四舍五入进了一位
            if number.point > whole {
                number.point -= whole;
                power += whole;
            }
        }
        let mut out = fixed(head, number);
        out.push('E');
        match (power < 0, &self.parts[at]) {
            (true, _) => out.push('-'),
            (false, Part::Exp(true)) => out.push('+'),
            _ => {}
        }
        let digits = Decimal::of(f64::from(power.abs()));
        out.push_str(&fixed(tail, digits));
        out
    }

    /// 分数：`at` 是 `/` 在第几个。
    fn fraction(&self, value: f64, at: usize) -> Option<String> {
        // 分母：写死的数，或者几位占位
        let (mut end, mut wide, mut given) = (at + 1, 0u32, String::new());
        for part in &self.parts[at + 1..] {
            match part {
                Part::Digit(ch) => {
                    wide += 1;
                    given.push(*ch);
                }
                Part::Lit(text) if text.bytes().all(|byte| byte.is_ascii_digit()) => {
                    given.push_str(text);
                }
                _ => break,
            }
            end += 1;
        }
        let given = given.parse::<u64>().ok().filter(|given| *given > 0);
        if end == at + 1 {
            return None;
        }
        let digit = |part: &Part| matches!(part, Part::Digit(_));
        let top = (self.parts[..at].iter().rposition(|part| !digit(part))).map_or(0, |at| at + 1);
        if top == at || value > 1e12 {
            return None;
        }
        let first = self.parts[..at].iter().position(digit)?;
        let mixed = first < top;
        let (mut whole, part) = match mixed {
            true => (value.trunc() as u64, value.fract()),
            false => (0, value),
        };
        let (mut over, bottom) = match given {
            Some(given) => ((part * given as f64).round() as u64, given),
            None => nearest(part, 10u64.pow(wide.clamp(1, 3)) - 1),
        };
        if mixed && over == bottom {
            (whole, over) = (whole + 1, 0);
        }
        let text = match (mixed, over) {
            (true, 0) => whole.to_string(),
            (true, _) if whole == 0 => format!("{over}/{bottom}"),
            (true, _) => format!("{whole} {over}/{bottom}"),
            (false, _) => format!("{over}/{bottom}"),
        };
        let words = |parts: &[Part]| -> String {
            (parts.iter())
                .filter_map(|part| match part {
                    Part::Lit(text) => Some(text.as_str()),
                    Part::Percent => Some("%"),
                    _ => None,
                })
                .collect()
        };
        let (before, after) = (words(&self.parts[..first]), words(&self.parts[end..]));
        Some(format!("{before}{text}{after}"))
    }
}

/// 分母不超过 `most` 的近似分数：连分数一步步逼近，和 Excel 的一样（π 是 3 1/7，不是更近的 3 14/99）。
fn nearest(value: f64, most: u64) -> (u64, u64) {
    let (mut last, mut now, mut rest) = ((0u64, 1u64), (1u64, 0u64), value);
    for _ in 0..40 {
        let whole = rest.floor();
        let step = whole as u64;
        let next = (
            step.saturating_mul(now.0).saturating_add(last.0),
            step.saturating_mul(now.1).saturating_add(last.1),
        );
        if next.1 > most {
            break;
        }
        (last, now) = (now, next);
        if rest - whole < 5e-8 {
            break;
        }
        rest = 1.0 / (rest - whole);
    }
    now
}

/// 小数点后面有几位占位。
fn places(parts: &[Part]) -> i32 {
    (parts.iter())
        .skip_while(|part| **part != Part::Point)
        .filter(|part| matches!(part, Part::Digit(_)))
        .count() as i32
}

/// 照占位写一个数：`parts` 里没有 `E`、`/`。
fn fixed(parts: &[Part], mut number: Decimal) -> String {
    let digit = |part: &Part| matches!(part, Part::Digit(_));
    let point = (parts.iter().position(|part| *part == Part::Point)).unwrap_or(parts.len());
    let (whole, rest) = parts.split_at(point);
    let last = whole.iter().rposition(digit);
    let mut grouped = false;
    for (at, _) in (whole.iter().enumerate()).filter(|(_, part)| **part == Part::Comma) {
        match last {
            // 占位中间的是千分位，最后面的每个缩小一千倍
            Some(last) if at < last => grouped |= whole[..at].iter().any(digit),
            Some(_) => number.point -= 3,
            None => {}
        }
    }
    for part in rest.iter().rev().take_while(|part| !digit(part)) {
        // `0.0,`
        if *part == Part::Comma && rest.iter().any(digit) {
            number.point -= 3;
        }
    }
    number.round(places(parts));
    let mut left: Vec<u8> = number.whole();
    // 从右往左写
    let first = whole.iter().position(digit);
    let (mut out, mut count) = (Vec::<String>::new(), 0);
    let mut put = |out: &mut Vec<String>, ch: char, counts: bool| {
        if counts && grouped && count > 0 && count % 3 == 0 {
            out.push(",".into());
        }
        count += usize::from(counts);
        out.push(ch.into());
    };
    for (at, part) in whole.iter().enumerate().rev() {
        match part {
            Part::Digit(mark) => {
                match (left.pop(), mark) {
                    (Some(byte), _) => put(&mut out, byte as char, true),
                    (None, '0') => put(&mut out, '0', true),
                    (None, '?') => out.push(" ".into()),
                    _ => {}
                }
                if Some(at) == first {
                    while let Some(byte) = left.pop() {
                        put(&mut out, byte as char, true);
                    }
                }
            }
            Part::Lit(text) => out.push(text.clone()),
            Part::Percent => out.push("%".into()),
            _ => {}
        }
    }
    out.reverse();
    let mut out = out.concat();
    // 小数点前面没有占位的，整数照样写
    if first.is_none() && point < parts.len() {
        out.push_str(&String::from_utf8(left).unwrap_or_default());
    }
    let fraction = number.fraction();
    let mut at = 0;
    for part in rest {
        match part {
            Part::Point => out.push('.'),
            Part::Digit(mark) => {
                let some = fraction.get(at).copied();
                match (some, mark) {
                    (Some(byte), _) => out.push(byte as char),
                    (None, '0') => out.push('0'),
                    (None, '?') => out.push(' '),
                    _ => {}
                }
                at += 1;
            }
            Part::Lit(text) => out.push_str(text),
            Part::Percent => out.push('%'),
            _ => {}
        }
    }
    out
}

/// 十进制的数：0.d₁d₂d₃… × 10 的 `point` 次方。Excel 照 15 位有效数字四舍五入，用二进制算会差一点
/// （1.005 取两位）。
#[derive(Debug, Clone, PartialEq)]
struct Decimal {
    /// ASCII 的数字，两头没有多余的 0；空的是 0
    digits: Vec<u8>,
    point: i32,
}

impl Decimal {
    fn of(value: f64) -> Decimal {
        let text = format!("{:.14e}", value.abs());
        let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
        let mut number = Decimal {
            digits: digits.bytes().filter(u8::is_ascii_digit).collect(),
            point: power.parse::<i32>().unwrap_or(0) + 1,
        };
        number.tidy();
        number
    }

    fn tidy(&mut self) {
        while self.digits.last() == Some(&b'0') {
            self.digits.pop();
        }
        let zeros = (self.digits.iter())
            .take_while(|digit| **digit == b'0')
            .count();
        self.digits.drain(..zeros);
        self.point -= zeros as i32;
        if self.digits.is_empty() {
            self.point = 0;
        }
    }

    /// 小数点后面留 `places` 位，四舍五入。
    fn round(&mut self, places: i32) {
        let keep = self.point.saturating_add(places);
        if keep < 0 {
            self.digits.clear();
        } else if (keep as usize) < self.digits.len() {
            let up = self.digits[keep as usize] >= b'5';
            self.digits.truncate(keep as usize);
            if up {
                let mut at = self.digits.len();
                loop {
                    let Some(back) = at.checked_sub(1) else {
                        self.digits.insert(0, b'1');
                        self.point += 1;
                        break;
                    };
                    at = back;
                    match self.digits[at] {
                        b'9' => self.digits[at] = b'0',
                        _ => {
                            self.digits[at] += 1;
                            break;
                        }
                    }
                }
            }
        }
        self.tidy();
    }

    /// 整数部分的各位；0 是空的。
    fn whole(&self) -> Vec<u8> {
        let count = self.point.max(0) as usize;
        let mut whole: Vec<u8> = self.digits.iter().take(count).copied().collect();
        whole.resize(count, b'0');
        whole
    }

    /// 小数部分的各位，末尾没有 0。
    fn fraction(&self) -> Vec<u8> {
        match self.point {
            _ if self.digits.is_empty() => Vec::new(),
            point if point >= 0 => self.digits.iter().skip(point as usize).copied().collect(),
            point => {
                let mut fraction = vec![b'0'; point.unsigned_abs() as usize];
                fraction.extend(&self.digits);
                fraction
            }
        }
    }
}

const DAYS_ZH: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

fn month_name(month: usize, count: usize, chinese: bool) -> String {
    const NAMES: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const ZH: [&str; 12] = [
        "一", "二", "三", "四", "五", "六", "七", "八", "九", "十", "十一", "十二",
    ];
    let at = month.clamp(1, 12) - 1;
    match (chinese, count) {
        (true, 3) => format!("{}月", at + 1),
        (true, _) => format!("{}月", ZH[at]),
        (_, 3) => NAMES[at][..3].to_string(),
        (_, 5) => NAMES[at][..1].to_string(),
        _ => NAMES[at].to_string(),
    }
}

fn day_name(day: usize, count: usize, chinese: bool) -> String {
    const NAMES: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    match (chinese, count) {
        (true, 3) => format!("周{}", DAYS_ZH[day]),
        (true, _) => format!("星期{}", DAYS_ZH[day]),
        (_, 3) => NAMES[day][..3].to_string(),
        _ => NAMES[day].to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(code: &str, value: f64) -> String {
        let format = NumFmt::parse(code).unwrap_or_else(|| panic!("{code}"));
        let shown = format.number(value, false);
        shown.map_or("（不套）".to_string(), |shown| shown.text)
    }

    #[test]
    fn 小数_千分位_百分比_货币() {
        for (code, value, want) in [
            ("0", 1234.5, "1235"),
            ("0.00", 1.005, "1.01"),
            ("0.00", 0.0, "0.00"),
            ("0.00", -1.5, "-1.50"),
            ("#,##0", 1234567.0, "1,234,567"),
            ("#,##0.00", 999.999, "1,000.00"),
            ("#,##0.00", 0.5, "0.50"),
            ("#.##", 0.5, ".5"),
            ("#.##", 12.0, "12."),
            (".00", 12.5, "12.50"),
            ("0.0#", 1.0, "1.0"),
            ("0%", 0.8604300781, "86%"),
            ("0.0%", 0.8604300781, "86.0%"),
            ("0.00%", 1.1377142857, "113.77%"),
            ("\"¥\"#,##0.00", 1280000.0, "¥1,280,000.00"),
            ("[$¥-804]#,##0.00", 1101350.5, "¥1,101,350.50"),
            ("[$€-2] #,##0.00", 9.9, "€ 9.90"),
            ("$#,##0.00", 1e15, "$1,000,000,000,000,000.00"),
            ("0,", 1_234_567.0, "1235"),
            ("0.0,,\"M\"", 1_234_567.0, "1.2M"),
            ("#,##0,K", 1_234_567.0, "1,235K"),
            ("000", 7.0, "007"),
            ("000-00-0000", 123456789.0, "123-45-6789"),
            ("(000) 0000-0000", 2112345678.0, "(021) 1234-5678"),
            ("0\"个\"", 3.0, "3个"),
            ("0.00\\d", 2.5, "2.50d"),
            ("General\"元\"", 12.5, "12.5元"),
            ("\"合计\"", 5.0, "合计"),
            ("0.00", 1e-20, "0.00"),
            ("0", 1e20, "100000000000000000000"),
        ] {
            assert_eq!(shown(code, value), want, "{code} {value}");
        }
    }

    #[test]
    fn 几段_正负零_条件_颜色() {
        let code = "#,##0.00_);[Red](#,##0.00)";
        assert_eq!(shown(code, 1234.5), "1,234.50");
        assert_eq!(shown(code, -1234.5), "(1,234.50)");
        let format = NumFmt::parse(code).unwrap();
        assert_eq!(format.number(-1.0, false).unwrap().color, "#ff0000");
        assert_eq!(format.number(1.0, false).unwrap().color, "");
        // 会计格式：填满格子的空白不要，零是一横
        let account = builtin(43, false).unwrap();
        assert_eq!(shown(account, -8.0), "(8.00)");
        assert_eq!(shown(account, 0.0), "-");
        assert_eq!(shown("0;-0;;@", 0.0), "");
        assert_eq!(shown(";;;", 5.0), "");
        let when = "[>=10000]0.0,\"千\";[<0]\"负\"0;0.0";
        assert_eq!(shown(when, 12345.0), "12.3千");
        assert_eq!(shown(when, -3.0), "负3");
        assert_eq!(shown(when, 5.0), "5.0");
        assert_eq!(shown("[=1]\"是\";[=0]\"否\";0", 1.0), "是");
        assert_eq!(shown("[>100]0;0.0", -5.0), "-5.0");
        let teal = NumFmt::parse("[Color 10]0").unwrap();
        assert_eq!(teal.number(1.0, false).unwrap().color, "#008000");
    }

    #[test]
    fn 科学记数_分数() {
        for (code, value, want) in [
            ("0.00E+00", 12345.0, "1.23E+04"),
            ("0.00E+00", 0.000123, "1.23E-04"),
            ("0.00E+00", 9.999, "1.00E+01"),
            ("0.0E-0", 1200.0, "1.2E3"),
            ("0.00E+00", 0.0, "0.00E+00"),
            ("##0.0E+0", 12345.0, "12.3E+3"),
            ("# ?/?", 1.5, "1 1/2"),
            ("# ?/?", 0.333, "1/3"),
            ("# ??/??", std::f64::consts::PI, "3 1/7"),
            ("# ?/?", 2.0, "2"),
            ("# ?/8", 0.5, "4/8"),
            ("?/?", 1.5, "3/2"),
            ("# ?/?", 0.999, "1"),
        ] {
            assert_eq!(shown(code, value), want, "{code} {value}");
        }
    }

    #[test]
    fn 日期_时间_时长() {
        for (code, value, want) in [
            ("yyyy-mm-dd", 46082.0, "2026-03-01"),
            ("yyyy/m/d;@", 46082.0, "2026/3/1"),
            ("yyyy\"年\"m\"月\"d\"日\"", 46082.5, "2026年3月1日"),
            ("[$-804]aaaa;@", 46082.0, "星期日"),
            ("d-mmm-yy", 46082.0, "1-Mar-26"),
            ("dddd, mmmm d", 46082.0, "Sunday, March 1"),
            ("[$-409]mmm d, yyyy", 46082.0, "Mar 1, 2026"),
            ("[$-804]mmmm dddd", 46082.0, "三月 星期日"),
            ("h:mm", 0.75, "18:00"),
            ("h:mm AM/PM", 0.75, "6:00 PM"),
            ("h:mm AM/PM", 0.0, "12:00 AM"),
            ("上午/下午h\"时\"mm\"分\"", 0.6, "下午2时24分"),
            (
                "yyyy-mm-dd hh:mm:ss",
                46_082.999_999_99,
                "2026-03-02 00:00:00",
            ),
            ("mm:ss.0", 0.001, "01:26.4"),
            ("mm:ss", 0.001, "01:26"),
            ("[h]:mm:ss", 1.104_166_666_7, "26:30:00"),
            ("[mm]:ss", 0.05, "72:00"),
            ("yyyy-mm-dd", 60.0, "1900-02-29"),
            ("yyyy-mm-dd", -1.0, "（不套）"),
            ("yyyy-mm-dd", 3e6, "（不套）"),
            ("yyyy.mm.dd", 46082.0, "2026.03.01"),
        ] {
            assert_eq!(shown(code, value), want, "{code} {value}");
        }
        let format = NumFmt::parse("yyyy-mm-dd").unwrap();
        assert!(format.is_date());
        assert_eq!(format.number(1.0, true).unwrap().text, "1904-01-02");
        assert!(!NumFmt::parse("0.00").unwrap().is_date());
    }

    #[test]
    fn 文字_常规_写坏的() {
        let text = |code: &str, text: &str| {
            let format = NumFmt::parse(code).unwrap();
            format.text(text).map(|shown| shown.text)
        };
        assert_eq!(text("@", "a").as_deref(), Some("a"));
        assert_eq!(text("\"编号 \"@", "7").as_deref(), Some("编号 7"));
        assert_eq!(text("0;0;0;\"—\"", "x").as_deref(), Some("—"));
        assert_eq!(text("0.00", "x"), None);
        // 写着「文本」的数照原样
        assert_eq!(NumFmt::parse("@").unwrap().number(5.0, false), None);
        assert_eq!(NumFmt::parse("General"), None);
        assert_eq!(NumFmt::parse(""), None);
        assert_eq!(NumFmt::parse(&"0".repeat(2000)), None);
        // 不完整的不出错
        for code in [
            "[", "[Red", "\"", "\\", "_", "*", "E+", "0E+", "/", "?/", "/?", ";", ";;;;;;",
            "[>a]0", "[$]", "[]", "%", ",", ".", "0.", ",0", "m", "s.0", "[h", "0/0", "é年0", "e+",
            "aaa",
        ] {
            if let Some(format) = NumFmt::parse(code) {
                for value in [0.0, -1.5, 1e300, 46082.3, 1e-300] {
                    let _ = format.number(value, false);
                }
                let _ = format.text("字");
            }
        }
    }

    #[test]
    fn 内置的都解得开() {
        for id in 1..60 {
            for chinese in [true, false] {
                if let Some(code) = builtin(id, chinese) {
                    assert!(NumFmt::parse(code).is_some(), "{id}");
                }
            }
        }
    }
}
