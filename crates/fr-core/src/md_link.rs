//! Markdown（对话的回复）和纯文字里能当链接的路径、网址：认出来（[`scan`]、[`scan_text`]）、改写成
//! 指向 `kuai:` 地址的链接（[`rewrite`]、[`rewrite_plain`]）、点了以后换回来（[`clicked`]）。认字的规则
//! 和终端里一样（[`crate::term_link`]）；问不问主机、怎么打开由各端自己做（电脑版对话页、手机）。

use std::ops::Range;

use crate::link_rule::{self, Rules};
use crate::term_link::{self, Target};

/// 改写出来的链接指向的地址开头
pub const SCHEME: &str = "kuai:";

/// 回复的 Markdown 源里能当链接的一处。
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    /// 在源里的字节范围（行内代码连同两边的反引号）
    pub range: Range<usize>,
    pub target: Target,
}

/// `text`（Markdown 源）里能当链接的各处，按先后：行内代码整段是一个网址、路径的，正文里的路径，两处里
/// 插件加的（`rules`）。代码块里的、已经是链接的（`[字](地址)`、`<地址>`）、正文里的网址（组件自己会认）
/// 不算。几处会叠在一起，改写时照 [`Target::rank`] 挑。
pub fn scan(text: &str, rules: &Rules) -> Vec<Spot> {
    let mut spots = Vec::new();
    // 代码块开着：围栏用的字、几个
    let mut fence: Option<(char, usize)> = None;
    // 上一行有没配上对的反引号（几个）：行内代码折到了这一行
    let mut carry: Option<usize> = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let body = line.trim_end_matches(['\n', '\r']);
        // 引用、缩进里的围栏也算
        let inner = body.trim_start_matches([' ', '\t', '>']);
        let run = |mark: char| inner.chars().take_while(|&c| c == mark).count();
        if let Some((mark, len)) = fence {
            let n = run(mark);
            if n >= len && inner[n..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        fence = ['`', '~'].into_iter().find_map(|mark| {
            let n = run(mark);
            (n >= 3 && (mark == '~' || !inner[n..].contains('`'))).then_some((mark, n))
        });
        if fence.is_some() {
            carry = None;
            continue;
        }
        if inner.is_empty() {
            carry = None;
            continue;
        }
        carry = scan_line(body, start, carry, rules, &mut spots);
    }
    spots
}

/// 一行里从 `from` 起连着的反引号有几个。
fn ticks(bytes: &[u8], from: usize) -> usize {
    bytes[from..].iter().take_while(|&&b| b == b'`').count()
}

/// 从 `from` 起找正好 `n` 个连着的反引号，返回它开始的位置。
fn closing(bytes: &[u8], mut from: usize, n: usize) -> Option<usize> {
    while from < bytes.len() {
        if bytes[from] != b'`' {
            from += 1;
            continue;
        }
        let run = ticks(bytes, from);
        if run == n {
            return Some(from);
        }
        from += run;
    }
    None
}

/// 看一行。`carry`：上一行没配上对的反引号（几个），这一行先找它的另一半。返回这一行没配上对的。
fn scan_line(
    body: &str,
    base: usize,
    carry: Option<usize>,
    rules: &Rules,
    spots: &mut Vec<Spot>,
) -> Option<usize> {
    let bytes = body.as_bytes();
    let mut at = 0;
    if let Some(n) = carry {
        match closing(bytes, 0, n) {
            Some(end) => at = end + n,
            None => return carry,
        }
    }
    let mut plain = at;
    while at < bytes.len() {
        match bytes[at] {
            // 转义的那个字照原样
            b'\\' => {
                at += 1;
                at += body[at..].chars().next().map_or(0, char::len_utf8);
            }
            b'`' => {
                scan_prose(&body[plain..at], base + plain, rules, spots);
                let n = ticks(bytes, at);
                let Some(end) = closing(bytes, at + n, n) else {
                    return Some(n);
                };
                let range = base + at..base + end + n;
                let found = whole(body[at + n..end].trim(), rules).into_iter();
                spots.extend(found.map(|target| Spot {
                    range: range.clone(),
                    target,
                }));
                at = end + n;
                plain = at;
            }
            // 已经是链接、图片的：整个跳过
            b'[' => match link_end(body, at) {
                Some(end) => {
                    scan_prose(&body[plain..at], base + plain, rules, spots);
                    at = end;
                    plain = at;
                }
                None => at += 1,
            },
            // `<https://…>`、HTML 标签
            b'<' => match body[at..].find('>') {
                Some(len) if !body[at..at + len].contains(char::is_whitespace) => {
                    scan_prose(&body[plain..at], base + plain, rules, spots);
                    at += len + 1;
                    plain = at;
                }
                _ => at += 1,
            },
            _ => at += 1,
        }
    }
    let plain = plain.min(body.len());
    scan_prose(&body[plain..], base + plain, rules, spots);
    None
}

/// 从 `[` 起和它配对的 `]` 在哪。
fn link_close(body: &str, open: usize) -> Option<usize> {
    let bytes = body.as_bytes();
    let mut depth = 0usize;
    let mut at = open;
    loop {
        match bytes.get(at)? {
            b'\\' => at += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
        at += 1;
    }
}

/// `[字](地址)`、`[字][名]` 从 `[` 起到哪结束；不是这两种写法是 None。
fn link_end(body: &str, open: usize) -> Option<usize> {
    let bytes = body.as_bytes();
    let close = link_close(body, open)?;
    let (end_mark, mut depth) = match bytes.get(close + 1)? {
        b'(' => (b')', 0usize),
        b'[' => return body[close + 1..].find(']').map(|len| close + 1 + len + 1),
        _ => return None,
    };
    let mut at = close + 1;
    loop {
        match bytes.get(at)? {
            b'\\' => at += 1,
            b'(' => depth += 1,
            b if *b == end_mark => {
                depth -= 1;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
        at += 1;
    }
}

/// Markdown 源里自己写的链接（`[字](地址)`、图片 `![字](地址)`）指向的路径、网址，按先后（地址的写法
/// 照终端里超链接的规则认，见 [`term_link::hyperlink_target`]）。代码块、行内代码里的不算。
pub fn link_targets(text: &str) -> Vec<Target> {
    let mut out = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for line in text.lines() {
        let inner = line.trim_start_matches([' ', '\t', '>']);
        let run = |mark: char| inner.chars().take_while(|&c| c == mark).count();
        if let Some((mark, len)) = fence {
            let n = run(mark);
            if n >= len && inner[n..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        fence = ['`', '~'].into_iter().find_map(|mark| {
            let n = run(mark);
            (n >= 3 && (mark == '~' || !inner[n..].contains('`'))).then_some((mark, n))
        });
        if fence.is_some() {
            continue;
        }
        let bytes = line.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            match bytes[at] {
                b'\\' => {
                    at += 1;
                    at += line[at..].chars().next().map_or(0, char::len_utf8);
                }
                b'`' => {
                    let n = ticks(bytes, at);
                    match closing(bytes, at + n, n) {
                        Some(end) => at = end + n,
                        None => break,
                    }
                }
                b'[' => {
                    let parts = link_close(line, at).zip(link_end(line, at));
                    match parts {
                        Some((close, end)) if bytes.get(close + 1) == Some(&b'(') => {
                            let dest = line[close + 2..end - 1].trim();
                            // `<地址>`；地址后面带标题的（`(a.md "说明")`）只取地址
                            let dest = match dest.strip_prefix('<') {
                                Some(rest) => rest.split('>').next().unwrap_or_default(),
                                None => dest.split_whitespace().next().unwrap_or_default(),
                            };
                            out.extend(term_link::hyperlink_target(dest));
                            // 链接里的字（图片套在链接里）照样往里看
                            at += 1;
                        }
                        _ => at += 1,
                    }
                }
                _ => at += 1,
            }
        }
    }
    out
}

/// 正文里写的网址（`https://…`、`http://…`），按先后；代码块里的不算，行内代码、链接里的算。
pub fn urls(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for line in text.lines() {
        let inner = line.trim_start_matches([' ', '\t', '>']);
        let run = |mark: char| inner.chars().take_while(|&c| c == mark).count();
        if let Some((mark, len)) = fence {
            let n = run(mark);
            if n >= len && inner[n..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        fence = ['`', '~'].into_iter().find_map(|mark| {
            let n = run(mark);
            (n >= 3 && (mark == '~' || !inner[n..].contains('`'))).then_some((mark, n))
        });
        if fence.is_some() {
            continue;
        }
        for spot in scan_text(line, Rules::none()) {
            if let Target::Url(url) = spot.target {
                out.push(url);
            }
        }
    }
    out
}

/// 行内代码里的字整段是一个网址、路径（前面的 `@` 不算），或者是插件加的。
fn whole(code: &str, rules: &Rules) -> Vec<Target> {
    let lead = code.chars().take_while(|&c| c == '@').count();
    let covers =
        |link: &term_link::Link| link.span.start <= lead && link.span.end == code.chars().count();
    // 路径里有成对的括号（`教程（新版）.pdf`）时 link_at 在括号处断开、盖不满整段
    let link = (term_link::link_at(code, lead).filter(covers))
        .or_else(|| term_link::bracketed_path_at(code, lead).filter(covers));
    let hits = rules.scan(code);
    let rule = hits.iter().find(|(range, _)| *range == (0..code.len()));
    (link.map(|link| link.target).into_iter())
        .chain(rule.map(|(_, target)| target.clone()))
        .collect()
}

/// 正文的一段里的路径、插件加的，按先后。
fn scan_prose(seg: &str, base: usize, rules: &Rules, spots: &mut Vec<Spot>) {
    let from = spots.len();
    scan_plain(seg, base, spots);
    let urls = match rules.is_empty() {
        true => Vec::new(),
        false => url_spots(seg),
    };
    add_rules(seg, base, rules, &urls, spots);
    spots[from..].sort_by_key(|spot| spot.range.start);
}

/// `seg` 里插件加的，网址（`urls`）里头的不算。方括号配不上对的不要：改写成链接就断了。
fn add_rules(seg: &str, base: usize, rules: &Rules, urls: &[Spot], spots: &mut Vec<Spot>) {
    let whole = |text: &str| {
        let mut open = 0i32;
        let step = |c| match c {
            '[' => 1,
            ']' => -1,
            _ => 0,
        };
        text.chars().all(|c| {
            open += step(c);
            open >= 0
        }) && open == 0
    };
    for (range, target) in rules.scan(seg).iter() {
        if !urls.iter().any(|url| overlap(&url.range, range)) && whole(&seg[range.clone()]) {
            spots.push(Spot {
                range: base + range.start..base + range.end,
                target: target.clone(),
            });
        }
    }
}

fn overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

/// 正文的一段（没有行内代码、链接）里的路径。
fn scan_plain(seg: &str, base: usize, spots: &mut Vec<Spot>) {
    let mut chars = seg.char_indices().peekable();
    while let Some(&(start, c)) = chars.peek() {
        if !term_link::path_char(c) {
            chars.next();
            continue;
        }
        // 连着的一串能出现在路径里的字，后面紧跟着的 `(12,5)` 一起看
        let mut end = start;
        while let Some(&(at, c)) = chars.peek() {
            if !term_link::path_char(c) {
                break;
            }
            end = at + c.len_utf8();
            chars.next();
        }
        let tail = match seg[end..].starts_with('(') {
            true => seg[end..].find(')').map_or(0, |len| len + 1),
            false => 0,
        };
        let token = &seg[start..end + tail];
        let lead = token.chars().take_while(|&c| c == '@').count();
        let Some(link) = term_link::link_at(token, lead) else {
            continue;
        };
        if !matches!(link.target, Target::Path { .. }) {
            continue;
        }
        let byte = |n: usize| {
            token
                .char_indices()
                .nth(n)
                .map_or(token.len(), |(at, _)| at)
        };
        let range = base + start + byte(link.span.start)..base + start + byte(link.span.end);
        // 括号里的行号用上了：跳过它；没用上的照常往后看
        let with_tail = range.end > base + end;
        spots.push(Spot {
            range,
            target: link.target,
        });
        while with_tail && chars.peek().is_some_and(|&(at, _)| at < end + tail) {
            chars.next();
        }
    }
}

/// 纯文字（不是 Markdown：发出去的话、提交说明）里能当链接的各处，按先后：网址、路径、插件加的。
pub fn scan_text(text: &str, rules: &Rules) -> Vec<Spot> {
    let mut spots = url_spots(text);
    let mut more = Vec::new();
    scan_plain(text, 0, &mut more);
    more.retain(|path| !spots.iter().any(|url| overlap(&url.range, &path.range)));
    add_rules(text, 0, rules, &spots, &mut more);
    spots.extend(more);
    spots.sort_by_key(|spot| spot.range.start);
    spots
}

/// 纯文字（提交说明）里不用问就点得了的各处：网址、插件加的，按先后，不叠着。
pub fn text_links(text: &str, rules: &Rules) -> Vec<Spot> {
    let spots = scan_text(text, rules);
    let keep = |spot: &Spot| !matches!(spot.target, Target::Path { .. });
    chosen(&spots, keep).into_iter().cloned().collect()
}

/// 正文里的网址，按先后。
fn url_spots(text: &str) -> Vec<Spot> {
    let mut spots: Vec<Spot> = Vec::new();
    let lower = text.to_ascii_lowercase();
    for (byte, _) in lower.match_indices("http") {
        if spots.last().is_some_and(|last| last.range.end > byte) {
            continue;
        }
        let at = text[..byte].chars().count();
        let Some(link) = term_link::link_at(text, at) else {
            continue;
        };
        if link.span.start != at || !matches!(link.target, Target::Url(_)) {
            continue;
        }
        let end = text[byte..]
            .char_indices()
            .nth(link.span.end - at)
            .map_or(text.len(), |(len, _)| byte + len);
        spots.push(Spot {
            range: byte..end,
            target: link.target,
        });
    }
    spots
}

/// 改写哪几处，按先后：`keep` 说算数的里，叠在一起的只留先的那个（[`Target::rank`]，一样的先写的算）。
fn chosen(spots: &[Spot], keep: impl Fn(&Spot) -> bool) -> Vec<&Spot> {
    let mut all: Vec<&Spot> = spots.iter().filter(|spot| keep(spot)).collect();
    all.sort_by_key(|spot| (spot.target.rank(), spot.range.start));
    let mut out: Vec<&Spot> = Vec::with_capacity(all.len());
    for spot in all {
        // `out` 按先后排着，只会和前后挨着的叠上
        let at = out.partition_point(|one| one.range.start < spot.range.start);
        let near = out[at.saturating_sub(1)..].iter().take(2);
        if near
            .into_iter()
            .all(|one| !overlap(&one.range, &spot.range))
        {
            out.insert(at, spot);
        }
    }
    out
}

/// 纯文字的一段照原样交给 Markdown：ASCII 标点前加反斜杠（Windows 路径里的 `\.`、`\_`、`<…>` 不会
/// 被当成 Markdown），换行写成硬换行，行首的空格换成不换行空格（Markdown 会吃掉行首的空格，多行命令的
/// 缩进就没了）。`line_start`：这一段是不是从行首开始，写完时跟着更新。
fn escape_into(seg: &str, line_start: &mut bool, out: &mut String) {
    for c in seg.chars() {
        match c {
            '\r' => continue,
            '\n' => {
                out.push_str("  \n");
                *line_start = true;
                continue;
            }
            ' ' if *line_start => {
                out.push('\u{a0}');
                continue;
            }
            '\t' if *line_start => {
                out.push_str("\u{a0}\u{a0}\u{a0}\u{a0}");
                continue;
            }
            c if c.is_ascii_punctuation() => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
        *line_start = false;
    }
}

/// 纯文字改写成 Markdown：`keep` 说算数的各处变成链接（显示的字照原样），别的照原样（见
/// [`escape_into`]）。
pub fn rewrite_plain(text: &str, spots: &[Spot], keep: impl Fn(&Spot) -> bool) -> String {
    let mut out = String::with_capacity(text.len() + spots.len() * 32 + 16);
    let (mut done, mut line_start) = (0, true);
    for spot in chosen(spots, keep) {
        escape_into(&text[done..spot.range.start], &mut line_start, &mut out);
        out.push('[');
        escape_into(&text[spot.range.clone()], &mut line_start, &mut out);
        out.push_str("](");
        out.push_str(&dest(&spot.target));
        out.push(')');
        done = spot.range.end;
    }
    escape_into(&text[done..], &mut line_start, &mut out);
    out
}

/// 把 `spots` 里 `keep` 说算数的各处改写成链接。
pub fn rewrite(text: &str, spots: &[Spot], keep: impl Fn(&Spot) -> bool) -> String {
    let mut out = String::with_capacity(text.len() + spots.len() * 32);
    let mut done = 0;
    for spot in chosen(spots, keep) {
        out.push_str(&text[done..spot.range.start]);
        out.push('[');
        out.push_str(&text[spot.range.clone()]);
        out.push_str("](");
        out.push_str(&dest(&spot.target));
        out.push(')');
        done = spot.range.end;
    }
    out.push_str(&text[done..]);
    out
}

/// 链接指向的地址：`kuai:u:网址`、`kuai:p:行:列:路径`（没有行号、列号写 0）、插件加的
/// `kuai:r:插件/编号:字:网址`（点了交给插件的没有网址），各段里字母数字和 `-._~/` 以外的字节写成 `%XX`
/// （括号、空格会让 Markdown 把地址截断）。
pub fn dest(target: &Target) -> String {
    let encode = |text: &str| {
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
    };
    match target {
        Target::Url(url) => format!("{SCHEME}u:{}", encode(url)),
        Target::Path { path, line, col } => format!(
            "{SCHEME}p:{}:{}:{}",
            line.unwrap_or(0),
            col.unwrap_or(0),
            encode(path)
        ),
        Target::Rule { link, text, url } => format!(
            "{SCHEME}r:{}:{}:{}",
            encode(link),
            encode(text),
            encode(url.as_deref().unwrap_or_default())
        ),
    }
}

/// [`dest`] 写的地址换回来；不是它写的是 None。
pub fn parse_dest(url: &str) -> Option<Target> {
    let decode = |text: &str| {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            let hex = (bytes[at] == b'%')
                .then(|| text.get(at + 1..at + 3))
                .flatten()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            match hex {
                Some(byte) => {
                    out.push(byte);
                    at += 3;
                }
                None => {
                    out.push(bytes[at]);
                    at += 1;
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    let rest = url.strip_prefix(SCHEME)?;
    if let Some(url) = rest.strip_prefix("u:") {
        return Some(Target::Url(decode(url)));
    }
    if let Some(rule) = rest.strip_prefix("r:") {
        let mut parts = rule.splitn(3, ':').map(decode);
        let (link, text, url) = (parts.next()?, parts.next()?, parts.next()?);
        // 回复里能照样写出这种地址：只打开网页
        if !url.is_empty() && !link_rule::opens(&url) {
            return None;
        }
        return Some(Target::Rule {
            link,
            text,
            url: (!url.is_empty()).then_some(url),
        });
    }
    let mut parts = rest.strip_prefix("p:")?.splitn(3, ':');
    let line: u32 = parts.next()?.parse().ok()?;
    let col: u32 = parts.next()?.parse().ok()?;
    Some(Target::Path {
        path: decode(parts.next()?),
        line: (line > 0).then_some(line),
        col: (col > 0).then_some(col),
    })
}

/// 点的链接指向哪、菜单顶上写什么：改写出来的按 [`parse_dest`]，回复里自己写的 Markdown 链接按
/// 终端里超链接的规则认。
pub fn clicked(url: &str) -> Option<(String, Target)> {
    let target = parse_dest(url).or_else(|| term_link::hyperlink_target(url.trim()))?;
    let shown = match &target {
        Target::Url(url) => url.clone(),
        Target::Path {
            path,
            line: Some(line),
            ..
        } => format!("{path}:{line}"),
        Target::Path { path, .. } => path.clone(),
        Target::Rule { text, url, .. } => url.clone().unwrap_or_else(|| text.clone()),
    };
    Some((shown, target))
}

#[cfg(test)]
mod tests {
    use super::{Rules, Spot, Target, dest, parse_dest, rewrite, rewrite_plain};

    /// 没有插件加的链接时。
    fn scan(text: &str) -> Vec<Spot> {
        super::scan(text, Rules::none())
    }

    fn scan_text(text: &str) -> Vec<Spot> {
        super::scan_text(text, Rules::none())
    }

    fn path(path: &str) -> Target {
        Target::Path {
            path: path.into(),
            line: None,
            col: None,
        }
    }

    /// 认出来的各处：源里的那几个字、指向哪。
    fn found(text: &str) -> Vec<(&str, Target)> {
        scan(text)
            .into_iter()
            .map(|spot| (&text[spot.range], spot.target))
            .collect()
    }

    #[test]
    fn 行内代码整段是路径或网址的算() {
        let text =
            "打开 `docs/design/a.html`（双击），截图在 `shots/v1-*.png`，运行 `cargo test -p x`。";
        assert_eq!(
            found(text),
            vec![("`docs/design/a.html`", path("docs/design/a.html"))]
        );
        assert_eq!(
            found("见 `src/main.rs:12:5` 和 ``http://localhost:3000/a``"),
            vec![
                (
                    "`src/main.rs:12:5`",
                    Target::Path {
                        path: "src/main.rs".into(),
                        line: Some(12),
                        col: Some(5),
                    }
                ),
                (
                    "``http://localhost:3000/a``",
                    Target::Url("http://localhost:3000/a".into())
                ),
            ]
        );
        // 路径里有成对的括号
        assert_eq!(
            found("PDF：`docs/教程（新版）.pdf`"),
            vec![("`docs/教程（新版）.pdf`", path("docs/教程（新版）.pdf"))]
        );
    }

    #[test]
    fn 正文里的路径算_网址和已有的链接不算() {
        let text = "改了 crates/fr-app/src/chat/mod.rs 和 README.md。见 https://example.com/a/b.html \
                    和 [架构](docs/架构.md)、<https://x.dev/y.md>。";
        assert_eq!(
            found(text),
            vec![
                (
                    "crates/fr-app/src/chat/mod.rs",
                    path("crates/fr-app/src/chat/mod.rs")
                ),
                ("README.md", path("README.md")),
            ]
        );
        // 行号写在括号里的
        assert_eq!(
            found("错误在 Foo.cs(12,5) 附近"),
            vec![(
                "Foo.cs(12,5)",
                Target::Path {
                    path: "Foo.cs".into(),
                    line: Some(12),
                    col: Some(5),
                }
            )]
        );
    }

    #[test]
    fn 代码块里的不算() {
        let text =
            "看 a/b.rs\n\n```sh\ncat src/main.rs\n```\n\n> ~~~\n> x/y.md\n> ~~~\n\n再看 c/d.rs\n";
        assert_eq!(
            found(text),
            vec![("a/b.rs", path("a/b.rs")), ("c/d.rs", path("c/d.rs"))]
        );
        // 折到下一行的行内代码：里面的不单独认
        assert_eq!(
            found("运行 `cat a/b.rs\nc/d.rs` 后看 e/f.rs"),
            vec![("e/f.rs", path("e/f.rs"))]
        );
    }

    #[test]
    fn 改写成链接_地址能换回来() {
        let text = "见 `docs/a.md:3` 和 docs/架构.md。";
        let spots = scan(text);
        assert_eq!(
            rewrite(text, &spots, |_| true),
            "见 [`docs/a.md:3`](kuai:p:3:0:docs/a.md) 和 \
             [docs/架构.md](kuai:p:0:0:docs/%E6%9E%B6%E6%9E%84.md)。"
        );
        // 不算数的照原样
        assert_eq!(rewrite(text, &spots, |_| false), text);
        for target in [
            Target::Url("http://localhost:3000/a?b=1&c=(2)".into()),
            Target::Path {
                path: r"C:\work\a b(1).txt".into(),
                line: Some(3),
                col: None,
            },
            path("docs/架构.md"),
        ] {
            let url = dest(&target);
            assert!(!url.contains(['(', ')', ' ', '\\']), "{url}");
            assert_eq!(parse_dest(&url), Some(target));
        }
        assert_eq!(parse_dest("docs/a.md"), None);
    }

    /// 纯文字（卡片、提示）：路径、网址都认，网址里的路径不另算。
    #[test]
    fn 纯文字里的路径和网址() {
        let text = "截图在 C:\\Users\\dev\\.config\\shots\\v2-shut.png（五栏），见 https://x.dev/a/b.md 和 docs/架构.md。";
        let spots: Vec<(&str, Target)> = scan_text(text)
            .into_iter()
            .map(|spot| (&text[spot.range], spot.target))
            .collect();
        assert_eq!(
            spots,
            vec![
                (
                    "C:\\Users\\dev\\.config\\shots\\v2-shut.png",
                    path("C:\\Users\\dev\\.config\\shots\\v2-shut.png")
                ),
                (
                    "https://x.dev/a/b.md",
                    Target::Url("https://x.dev/a/b.md".into())
                ),
                ("docs/架构.md", path("docs/架构.md")),
            ]
        );
    }

    /// 纯文字交给 Markdown 前：标点转义（反斜杠、`<…>`、`*` 照原样显示），换行是硬换行；算数的变成
    /// 链接，显示的字照原样。
    #[test]
    fn 纯文字照原样显示() {
        let text = "运行 <cmd> 前看 a\\_b*c\n1. 第二行";
        assert_eq!(
            rewrite_plain(text, &scan_text(text), |_| false),
            "运行 \\<cmd\\> 前看 a\\\\\\_b\\*c  \n1\\. 第二行"
        );
        let text = "改 C:\\a\\.b\\x.rs？";
        let linked = rewrite_plain(text, &scan_text(text), |_| true);
        assert_eq!(
            linked,
            format!(
                "改 [C\\:\\\\a\\\\\\.b\\\\x\\.rs]({})？",
                dest(&path("C:\\a\\.b\\x.rs"))
            )
        );
        // 多行命令的缩进留着（行首空格换成不换行空格），行中间的空格、Windows 的 \r\n 照常
        let text = "if a:\r\n  run  x\n\tend";
        assert_eq!(
            rewrite_plain(text, &scan_text(text), |_| false),
            "if a\\:  \n\u{a0}\u{a0}run  x  \n\u{a0}\u{a0}\u{a0}\u{a0}end"
        );
    }

    #[test]
    fn 插件加的改写成链接_网址里头的_链接里的不动() {
        let rules = crate::link_rule::tests::rules();
        let to = |text: &str, url: &str| {
            format!(
                "[{text}]({})",
                dest(&Target::Rule {
                    link: if text.contains('#') {
                        "p/issue"
                    } else {
                        "p/ticket"
                    }
                    .into(),
                    text: text.trim_matches('`').into(),
                    url: Some(url.into()),
                })
            )
        };
        let ticket = |text: &str| {
            let id = text.trim_matches('`');
            to(text, &format!("https://t.example/browse/{id}"))
        };
        let md = |text: &str| rewrite(text, &super::scan(text, &rules), |_| true);
        assert_eq!(
            md("修好 CORE-7，关 #12。见 `CORE-8`、`x CORE-9`"),
            format!(
                "修好 {}，关 {}。见 {}、`x CORE-9`",
                ticket("CORE-7"),
                to("#12", "https://git.example/a/b/issues/12"),
                ticket("`CORE-8`")
            )
        );
        for same in [
            "https://t.example/browse/CORE-7",
            "[CORE-7](https://a.example)",
            "<https://t.example/CORE-7>",
            "```\nCORE-7\n```",
        ] {
            assert_eq!(md(same), same);
        }
        // 叠在一起：带扩展名的路径先，别的路径后；路径不在的轮到插件加的
        let kept = |text: &str, paths: bool| {
            rewrite(text, &super::scan(text, &rules), |spot| {
                paths || !matches!(spot.target, Target::Path { .. })
            })
        };
        assert!(kept("改 src/CORE-7.rs", true).contains("[src/CORE-7.rs](kuai:p:"));
        assert_eq!(
            kept("改 src/CORE-7.rs", false),
            format!("改 src/{}.rs", ticket("CORE-7"))
        );
        assert_eq!(
            kept("切到 feature/CORE-7", true),
            format!("切到 feature/{}", ticket("CORE-7"))
        );
        // 纯文字
        let text = "修好 CORE-7（https://t.example/CORE-8）";
        let spots = super::scan_text(text, &rules);
        let found: Vec<&str> = spots.iter().map(|spot| &text[spot.range.clone()]).collect();
        assert_eq!(found, ["CORE-7", "https://t.example/CORE-8"]);
    }

    #[test]
    fn 提交说明里点得了的_路径不算() {
        let rules = crate::link_rule::tests::rules();
        let text = "修 CORE-7：src/a.rs 见 https://t.example/CORE-8";
        let found: Vec<&str> = (super::text_links(text, &rules).into_iter())
            .map(|spot| &text[spot.range])
            .collect();
        assert_eq!(found, ["CORE-7", "https://t.example/CORE-8"]);
    }

    #[test]
    fn 插件加的地址能换回来_不是网页的不认() {
        let rule = |url: Option<&str>| Target::Rule {
            link: "p/x".into(),
            text: "a:b (c)".into(),
            url: url.map(str::to_string),
        };
        for one in [rule(None), rule(Some("https://x.dev/?a=b:c"))] {
            assert_eq!(parse_dest(&dest(&one)), Some(one));
        }
        assert_eq!(parse_dest(&dest(&rule(Some("javascript:alert(1)")))), None);
        assert_eq!(parse_dest("kuai:r:p/x:a"), None);
    }
}
