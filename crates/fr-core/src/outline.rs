//! 大纲：一份 Markdown 里的标题，各端照它跳转。
//!
//! 照排版用的口径认（CommonMark 加 GFM 的表格、删除线）：`#` 式、下划线式的都算，引用、列表里的也算；代码块、
//! 注释里的不算。单独成块的 HTML 标题（`<h1 align="center">`）网页、电脑版会照标题排，也算，另作记号
//! （[`Heading::html`]）：手机照原文写，不排成标题。
//!
//! 开头的 front matter 不算。排版的几家都不认它：`---` 之间最后一行会被当成下划线式的标题。所以排之前先用
//! [`split_front`] 去掉它，[`Heading::nth`] 才对得上。
//!
//! 只认块、一行行扫过去，不用排版的那个库（`markdown`）：它对大文件是平方级的，2 MB 要一分钟，网页上算会卡住。
//! 测试里拿它核对。

use std::collections::HashSet;
use std::ops::Range;

use serde::{Deserialize, Serialize};

/// 一个标题。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heading {
    /// 第几级，1～6
    pub level: u8,
    /// 去掉记号的字，一行
    pub text: String,
    /// 在原文的第几行，从 1 起；不是照原文列的（网页里的）没有，是 0
    #[serde(default, skip_serializing_if = "is_zero")]
    pub line: u32,
    /// 排出来是第几个标题，从 0 起。没有字的不列，但占着一个
    #[serde(default)]
    pub nth: u32,
    /// 是写成 HTML 的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub html: bool,
    /// 网页里的：标题元素的 `id`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// 一个标题最多留这么多字
const TEXT_MAX: usize = 200;
/// 去记号时最多看这么多字节
const RAW_MAX: usize = 2000;
/// 最多列这么多个
const MAX: usize = 5000;
/// 引用、列表最多套这么多层，再深的当成普通的字
const DEPTH_MAX: usize = 100;

/// 开头的 front matter（`---`、`+++` 各占一行围着的）和后面的正文；没有的前一半是空的。
pub fn split_front(text: &str) -> (&str, &str) {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = body.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return ("", text);
    };
    let fence = first.trim_end();
    if fence != "---" && fence != "+++" {
        return ("", text);
    }
    let mut at = text.len() - body.len() + first.len();
    for line in lines {
        at += line.len();
        // YAML 也可以用 `...` 收尾
        let end = line.trim_end();
        if end == fence || (fence == "---" && end == "...") {
            return text.split_at(at);
        }
    }
    ("", text)
}

/// 全文里的标题，照先后。
pub fn of(text: &str) -> Vec<Heading> {
    let (front, body) = split_front(text);
    let mut number = front.matches('\n').count() as u32;
    let mut scan = Scan {
        found: Found {
            names: definitions(body),
            ..Found::default()
        },
        ..Scan::default()
    };
    for line in body.trim_start_matches('\u{feff}').lines() {
        number = number.saturating_add(1);
        match line.contains('\t') {
            true => scan.line(&untab(line), number),
            false => scan.line(line, number),
        }
        if scan.found.list.len() >= MAX {
            break;
        }
    }
    scan.end_leaf();
    scan.found.list
}

/// 链接的定义（`[名字]: 地址`，常放在文末）有哪些名字：标题里的 `[名字]` 是它才去掉方括号。
fn definitions(text: &str) -> HashSet<String> {
    (text.lines())
        .filter_map(|line| defined(line.trim_start()))
        .filter(|name| !name.starts_with('^') && name.len() < 1000)
        .map(folded)
        .collect()
}

/// 这一行是链接、脚注的定义：定义的名字。
fn defined(line: &str) -> Option<&str> {
    let name = line.strip_prefix('[')?.split_once("]:")?.0;
    (!name.replace("\\]", "").contains(']')).then_some(name)
}

/// 名字的比法：不分大小写，空白算一样的。
fn folded(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

/// 制表符照四格一停换成空格：下面都照格数算。
fn untab(line: &str) -> String {
    let (mut out, mut col) = (String::with_capacity(line.len() + 8), 0);
    for ch in line.chars() {
        if ch == '\t' {
            let wide = 4 - col % 4;
            out.push_str(&"    "[..wide]);
            col += wide;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    out
}

// ---------- 认块 ----------

/// 套在外面的一层。
enum Outer {
    Quote,
    /// 列表的一项：里面的内容缩进几格
    Item(usize),
}

/// 正写到一半的一块。
#[derive(Default)]
enum Leaf {
    #[default]
    None,
    /// 一段字：从第几行起。后面跟着下划线的就是标题
    Text {
        line: u32,
        text: String,
    },
    Table,
    /// 代码块：围栏用的字、有几个
    Fence(u8, usize),
    /// HTML 块：到哪为止、从第几行起
    Html {
        end: HtmlEnd,
        line: u32,
        text: String,
    },
}

#[derive(Clone, Copy)]
enum HtmlEnd {
    /// 碰到这几个字的那一行（不分大小写）
    With(&'static str),
    Blank,
}

#[derive(Default)]
struct Scan {
    outer: Vec<Outer>,
    leaf: Leaf,
    found: Found,
}

fn spaces(text: &str) -> usize {
    text.bytes().take_while(|byte| *byte == b' ').count()
}

impl Scan {
    fn line(&mut self, line: &str, number: u32) {
        let mut rest = line;
        // 外面的几层还在不在
        let mut matched = 0;
        for one in &self.outer {
            let indent = spaces(rest);
            match one {
                Outer::Quote => match rest[indent..].strip_prefix('>') {
                    Some(inside) if indent <= 3 => {
                        rest = inside.strip_prefix(' ').unwrap_or(inside);
                    }
                    _ => break,
                },
                Outer::Item(_) if indent == rest.len() => {}
                Outer::Item(width) if indent >= *width => rest = &rest[*width..],
                Outer::Item(_) => break,
            }
            matched += 1;
        }
        // 都在：这一行接着写的那一块
        let mut all = matched == self.outer.len();
        match &mut self.leaf {
            Leaf::Fence(mark, len) if all => {
                if closes_fence(rest, *mark, *len) {
                    self.leaf = Leaf::None;
                }
                return;
            }
            Leaf::Html { end, text, .. } if all => {
                let done = match end {
                    HtmlEnd::Blank => rest.trim().is_empty(),
                    HtmlEnd::With(word) => contains(rest, word),
                };
                text.push('\n');
                text.push_str(rest);
                if done {
                    self.end_leaf();
                }
                return;
            }
            Leaf::Fence(..) | Leaf::Html { .. } => self.close(matched),
            _ => {}
        }
        // 这一行新起的块
        loop {
            let indent = spaces(rest);
            let body = &rest[indent..];
            if body.trim().is_empty() {
                return self.close(matched);
            }
            let in_text = matches!(self.leaf, Leaf::Text { .. });
            if indent >= 4 {
                // 段落里的只是缩进，别处的是代码
                match in_text {
                    true => break,
                    false => return self.close(matched),
                }
            }
            if let Some(inside) = body.strip_prefix('>')
                && matched < DEPTH_MAX
            {
                self.close(matched);
                self.outer.push(Outer::Quote);
                (matched, all) = (matched + 1, true);
                rest = inside.strip_prefix(' ').unwrap_or(inside);
                continue;
            }
            if let Some((level, text)) = hashed(body) {
                self.close(matched);
                let text = plain(text, &self.found.names);
                return self.found.push(level, &text, number, false);
            }
            if let Some((mark, len)) = opens_fence(body) {
                self.close(matched);
                self.leaf = Leaf::Fence(mark, len);
                return;
            }
            if let Some(end) = opens_html(body, in_text) {
                self.close(matched);
                self.leaf = Leaf::Html {
                    end,
                    line: number,
                    text: body.to_string(),
                };
                if matches!(end, HtmlEnd::With(word) if contains(body, word)) {
                    self.end_leaf();
                }
                return;
            }
            if let Leaf::Text { line, text } = &self.leaf
                && all
            {
                if let Some(level) = underlined(body) {
                    let (line, text) = (*line, without_definitions(text));
                    if let Some((skipped, text)) = text {
                        let text = plain(text, &self.found.names);
                        self.leaf = Leaf::None;
                        return self.found.push(level, &text, line + skipped, false);
                    }
                } else if let Some(count) = columns(body, true)
                    && columns(text.lines().last().unwrap_or(""), false) == Some(count)
                {
                    self.leaf = Leaf::Table;
                    return;
                }
            }
            if rule(body) {
                return self.close(matched);
            }
            if let Some((width, start)) = item(body)
                && matched < DEPTH_MAX
            {
                let inside = &body[width.min(body.len())..];
                let empty = inside.trim().is_empty();
                // 打断一段字的：不能是空的，编号要从 1 起
                if !(in_text && all && (empty || start.is_some_and(|start| start != 1))) {
                    self.close(matched);
                    // 记号后面空得多的，多出来的是代码的缩进
                    let gap = match spaces(inside) {
                        gap @ 1..=4 if !empty => gap,
                        _ => 1,
                    };
                    self.outer.push(Outer::Item(indent + width + gap));
                    (matched, all) = (matched + 1, true);
                    rest = inside.get(gap..).unwrap_or("");
                    continue;
                }
            }
            break;
        }
        // 普通的字：接着写的那一段（外面少写了几层 `>` 的也算），或者新起一段
        let body = rest.trim();
        match &mut self.leaf {
            Leaf::Text { text, .. } => {
                text.push('\n');
                text.push_str(body);
            }
            Leaf::Table if all => {}
            _ => {
                self.close(matched);
                self.leaf = Leaf::Text {
                    line: number,
                    text: body.to_string(),
                };
            }
        }
    }

    /// 写到一半的收尾，外面只留 `keep` 层。
    fn close(&mut self, keep: usize) {
        self.end_leaf();
        self.outer.truncate(keep);
    }

    fn end_leaf(&mut self) {
        let Leaf::Html { line, text, .. } = std::mem::take(&mut self.leaf) else {
            return;
        };
        let (mut above, mut from) = (0, 0);
        for (level, range) in html_headings(&text) {
            above += text[from..range.start].matches('\n').count() as u32;
            from = range.start;
            let words = html_words(&text[range]);
            self.found.push(level, &words, line + above, true);
        }
    }
}

/// `#` 式的：第几级和后面的字（末尾的 `#` 去掉）。
fn hashed(body: &str) -> Option<(u8, &str)> {
    let level = body.bytes().take_while(|byte| *byte == b'#').count();
    let text = &body[level..];
    if !(1..=6).contains(&level) || !(text.is_empty() || text.starts_with(' ')) {
        return None;
    }
    let text = text.trim();
    let bare = text.trim_end_matches('#');
    let text = match bare.is_empty() || bare.ends_with(' ') {
        true => bare.trim_end(),
        false => text,
    };
    Some((level as u8, text))
}

/// 下划线：`===` 是一级，`---` 是二级。
fn underlined(body: &str) -> Option<u8> {
    let body = body.trim_end();
    match body.bytes().next()? {
        b'=' if body.bytes().all(|byte| byte == b'=') => Some(1),
        b'-' if body.bytes().all(|byte| byte == b'-') => Some(2),
        _ => None,
    }
}

/// 去掉开头几行链接的定义（`[名字]: 地址`）；第一项是去掉了几行。全是定义的是 None。
fn without_definitions(text: &str) -> Option<(u32, &str)> {
    let (mut rest, mut skipped) = (text, 0);
    while rest.lines().next().and_then(defined).is_some() {
        let (_, after) = rest.split_once('\n')?;
        (rest, skipped) = (after, skipped + 1);
    }
    Some((skipped, rest))
}

/// 分隔线。
fn rule(body: &str) -> bool {
    let Some(mark @ (b'-' | b'*' | b'_')) = body.bytes().next() else {
        return false;
    };
    (body.bytes()).all(|byte| byte == mark || byte == b' ')
        && body.bytes().filter(|byte| *byte == mark).count() >= 3
}

/// 列表的一项：记号几格宽，编号的是几。
fn item(body: &str) -> Option<(usize, Option<u32>)> {
    let bytes = body.as_bytes();
    let (width, start) = match bytes[0] {
        b'-' | b'+' | b'*' => (1, None),
        _ => {
            let digits = bytes
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            if !(1..=9).contains(&digits) || !matches!(bytes.get(digits), Some(b'.' | b')')) {
                return None;
            }
            (digits + 1, body[..digits].parse().ok())
        }
    };
    matches!(bytes.get(width), None | Some(b' ')).then_some((width, start))
}

fn opens_fence(body: &str) -> Option<(u8, usize)> {
    let mark = body
        .bytes()
        .next()
        .filter(|byte| matches!(byte, b'`' | b'~'))?;
    let len = body.bytes().take_while(|byte| *byte == mark).count();
    let inline = mark == b'`' && body[len..].contains('`');
    (len >= 3 && !inline).then_some((mark, len))
}

fn closes_fence(rest: &str, mark: u8, len: usize) -> bool {
    let indent = spaces(rest);
    let body = rest[indent..].trim_end();
    indent <= 3 && body.len() >= len && body.bytes().all(|byte| byte == mark)
}

/// 表格的一行有几格；`line`：是表头下面那一行（`| --- | :-: |`）才算。
fn columns(row: &str, line: bool) -> Option<usize> {
    let row = row.trim();
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = row.strip_suffix('|').unwrap_or(row);
    let (mut count, mut from, mut skip) = (0, 0, false);
    let mut fits = |cell: &str| {
        let cell = cell.trim();
        let dashes = cell.strip_prefix(':').unwrap_or(cell);
        let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
        count += 1;
        !line || (!dashes.is_empty() && dashes.bytes().all(|byte| byte == b'-'))
    };
    for (at, byte) in row.bytes().enumerate() {
        match byte {
            _ if std::mem::take(&mut skip) => {}
            b'\\' => skip = true,
            b'|' => {
                if !fits(&row[from..at]) {
                    return None;
                }
                from = at + 1;
            }
            _ => {}
        }
    }
    fits(&row[from..]).then_some(count)
}

/// 这几个标签开头的，到空行为止。
const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "base",
    "basefont",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "legend",
    "li",
    "link",
    "main",
    "menu",
    "menuitem",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
];

fn contains(line: &str, word: &str) -> bool {
    let word = word.as_bytes();
    (line.as_bytes().windows(word.len())).any(|part| part.eq_ignore_ascii_case(word))
}

/// 起头的是不是 HTML 块，到哪为止。`in_text`：前面还有没写完的一段字，单独一个标签打断不了它。
fn opens_html(body: &str, in_text: bool) -> Option<HtmlEnd> {
    let inside = body.strip_prefix('<')?;
    for (start, end) in [("!--", "-->"), ("?", "?>"), ("![CDATA[", "]]>")] {
        if inside.starts_with(start) {
            return Some(HtmlEnd::With(end));
        }
    }
    if let Some(name) = inside.strip_prefix('!') {
        let letter = name.starts_with(|ch: char| ch.is_ascii_alphabetic());
        return letter.then_some(HtmlEnd::With(">"));
    }
    let name = inside.strip_prefix('/').unwrap_or(inside);
    let len = (name.bytes())
        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        .count();
    let (name, after) = name.split_at(len);
    let ends = after.is_empty() || after.starts_with([' ', '>']);
    for (tag, end) in [
        ("script", "</script>"),
        ("pre", "</pre>"),
        ("style", "</style>"),
        ("textarea", "</textarea>"),
    ] {
        if name.eq_ignore_ascii_case(tag) && ends && !inside.starts_with('/') {
            return Some(HtmlEnd::With(end));
        }
    }
    if BLOCK_TAGS.iter().any(|tag| name.eq_ignore_ascii_case(tag))
        && (ends || after.starts_with("/>"))
    {
        return Some(HtmlEnd::Blank);
    }
    // 一行里只有一个完整的标签
    let whole = !in_text
        && name.starts_with(|ch: char| ch.is_ascii_alphabetic())
        && tag_end(body).is_some_and(|end| body[end..].trim().is_empty());
    whole.then_some(HtmlEnd::Blank)
}

/// `<` 开头的一个标签到哪为止（引号里的 `>` 不算）；不像标签的是 None。
fn tag_end(text: &str) -> Option<usize> {
    let inside = &text[1..];
    let name = inside.strip_prefix('/').unwrap_or(inside);
    if !name.starts_with(|ch: char| ch.is_ascii_alphabetic()) {
        return None;
    }
    let len = (name.bytes())
        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        .count();
    if !name[len..].starts_with([' ', '\n', '/', '>']) {
        return None;
    }
    let mut quote = None;
    for (at, byte) in text.bytes().enumerate().skip(1) {
        match (byte, quote) {
            (b'"' | b'\'', None) => quote = Some(byte),
            (_, Some(open)) if open == byte => quote = None,
            (_, Some(_)) => {}
            (b'>', None) => return Some(at + 1),
            (b'<', None) => return None,
            _ => {}
        }
    }
    None
}

// ---------- 标题里的字 ----------

#[derive(Default)]
struct Found {
    list: Vec<Heading>,
    count: u32,
    /// 定义过的链接
    names: HashSet<String>,
}

impl Found {
    fn push(&mut self, level: u8, text: &str, line: u32, html: bool) {
        let nth = self.count;
        self.count += 1;
        let text = one_line(text);
        if !text.is_empty() && self.list.len() < MAX {
            self.list.push(Heading {
                level: level.clamp(1, 6),
                text,
                line,
                nth,
                html,
                id: String::new(),
            });
        }
    }
}

/// 空白连成一个空格，太长的截掉。
pub fn one_line(text: &str) -> String {
    let mut out = String::new();
    for (at, word) in text.split_whitespace().enumerate() {
        if at > 0 {
            out.push(' ');
        }
        out.push_str(word);
    }
    if let Some((at, _)) = out.char_indices().nth(TEXT_MAX) {
        out.truncate(at);
        out.push('…');
    }
    out
}

/// 一截字，或者一串可能是强调的记号。
enum Piece {
    Text(String),
    Mark {
        ch: char,
        len: usize,
        opens: bool,
        closes: bool,
    },
}

/// 行内的记号去掉：链接、代码、加粗只留字，图片写说明，标签、脚注的号不要。
fn plain(text: &str, names: &HashSet<String>) -> String {
    let mut end = text.len().min(RAW_MAX);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut pieces = Vec::new();
    pieces_of(&text[..end], names, 0, &mut pieces);
    unmark(&mut pieces);
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) => out.push_str(&text),
            Piece::Mark { ch, len, .. } => out.extend(std::iter::repeat_n(ch, len)),
        }
    }
    out
}

fn pieces_of(text: &str, names: &HashSet<String>, depth: usize, out: &mut Vec<Piece>) {
    let pairs = brackets(text);
    let (mut buffer, mut at) = (String::new(), 0);
    let flush = |buffer: &mut String, out: &mut Vec<Piece>| {
        if !buffer.is_empty() {
            out.push(Piece::Text(std::mem::take(buffer)));
        }
    };
    while let Some(ch) = text[at..].chars().next() {
        let rest = &text[at..];
        match ch {
            '\\' => match rest[1..].chars().next() {
                Some(next) if next.is_ascii_punctuation() => {
                    buffer.push(next);
                    at += 2;
                    continue;
                }
                // 换行
                Some('\n') => {
                    at += 1;
                    continue;
                }
                _ => {}
            },
            '`' => {
                let len = rest.bytes().take_while(|byte| *byte == b'`').count();
                if let Some(inside) = code_span(rest, len) {
                    at += len * 2 + inside.len();
                    // 两头各有一个空格的去掉
                    let bare = (inside.strip_prefix(' ')).and_then(|text| text.strip_suffix(' '));
                    buffer.push_str(
                        bare.filter(|text| !text.trim().is_empty())
                            .unwrap_or(inside),
                    );
                } else {
                    buffer.push_str(&rest[..len]);
                    at += len;
                }
                continue;
            }
            '&' => {
                if let Some((ch, len)) = entity(rest) {
                    buffer.push(ch);
                    at += len;
                    continue;
                }
            }
            '<' => {
                if let Some(note) = rest.strip_prefix("<!--")
                    && let Some(end) = note.find("-->")
                {
                    at += end + 7;
                    continue;
                }
                let end = rest.find('>').map_or(0, |end| end + 1);
                let inside = rest.get(1..end.saturating_sub(1)).unwrap_or("");
                // `<https://…>`、`<a@b.c>`
                if !inside.contains([' ', '<']) && (inside.contains(':') || inside.contains('@')) {
                    buffer.push_str(inside);
                    at += end;
                    continue;
                }
                if let Some(end) = tag_end(rest) {
                    at += end;
                    continue;
                }
            }
            '!' | '[' => {
                let open = at + usize::from(ch == '!');
                if let Some(close) = closed_at(&pairs, open) {
                    let inside = &text[open + 1..close];
                    if inside.starts_with('^') && ch == '[' {
                        at = close + 1;
                        continue;
                    }
                    let named = || names.contains(&folded(inside)).then_some(0);
                    let after = &text[close + 1..];
                    let target = match after.strip_prefix('[') {
                        // `[字][名字]`、`[名字][]`
                        Some(_) => closed_at(&pairs, close + 1).and_then(|end| {
                            let name = Some(&text[close + 2..end]).filter(|name| !name.is_empty());
                            let known = names.contains(&folded(name.unwrap_or(inside)));
                            known.then_some(end - close)
                        }),
                        None => link_target(after),
                    };
                    if let Some(len) = target.or_else(named) {
                        flush(&mut buffer, out);
                        match depth < 4 {
                            true => pieces_of(inside, names, depth + 1, out),
                            false => buffer.push_str(inside),
                        }
                        at = close + 1 + len;
                        continue;
                    }
                }
            }
            '*' | '_' | '~' => {
                let len = rest.chars().take_while(|one| *one == ch).count();
                let before = text[..at].chars().next_back();
                let after = rest[len..].chars().next();
                flush(&mut buffer, out);
                out.push(mark(ch, len, before, after));
                at += len;
                continue;
            }
            _ => {}
        }
        buffer.push(ch);
        at += ch.len_utf8();
    }
    flush(&mut buffer, out);
}

/// 一对对方括号在哪；转义的、代码里的不算。
fn brackets(text: &str) -> Vec<(usize, usize)> {
    let (mut open, mut pairs, mut at) = (Vec::new(), Vec::new(), 0);
    let bytes = text.as_bytes();
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 1,
            b'`' => {
                let len = bytes[at..].iter().take_while(|byte| **byte == b'`').count();
                at += match code_span(&text[at..], len) {
                    Some(inside) => len * 2 + inside.len(),
                    None => len,
                };
                continue;
            }
            b'[' => open.push(at),
            b']' => pairs.extend(open.pop().map(|open| (open, at))),
            _ => {}
        }
        at += 1;
    }
    pairs.sort_unstable();
    pairs
}

/// 第 `open` 个字节上的 `[` 和哪个 `]` 是一对。
fn closed_at(pairs: &[(usize, usize)], open: usize) -> Option<usize> {
    let at = pairs.binary_search_by_key(&open, |pair| pair.0).ok()?;
    Some(pairs[at].1)
}

/// `len` 个反引号围着的代码；没有收尾的是 None。
fn code_span(rest: &str, len: usize) -> Option<&str> {
    let inside = &rest[len..];
    let (bytes, mut at) = (inside.as_bytes(), 0);
    while at < bytes.len() {
        let run = bytes[at..].iter().take_while(|byte| **byte == b'`').count();
        if run == len {
            return Some(&inside[..at]);
        }
        at += run.max(1);
    }
    None
}

/// `]` 后面跟着的 `(地址)` 有多长；不是链接的是 None。
fn link_target(after: &str) -> Option<usize> {
    let (mut depth, mut skip, mut angle, mut title) = (0, false, false, None);
    for (at, byte) in after.bytes().enumerate() {
        match byte {
            b'(' if at == 0 => depth = 1,
            _ if at == 0 => return None,
            _ if std::mem::take(&mut skip) => {}
            b'\\' => skip = true,
            // 后面引号里的说明
            _ if title.is_some() => title = title.filter(|open| *open != byte),
            b'"' | b'\'' if after.as_bytes()[at - 1] == b' ' => title = Some(byte),
            b'<' if at == 1 => angle = true,
            b'>' => angle = false,
            _ if angle => {}
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// 一个实体（`&amp;`、`&#39;`）是什么字、多长。
fn entity(rest: &str) -> Option<(char, usize)> {
    let end = rest.bytes().take(12).position(|byte| byte == b';')?;
    let name = &rest[1..end];
    let ch = match name.strip_prefix('#') {
        Some(number) => {
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code).filter(|ch| *ch != '\0')?
        }
        None => match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" | "ensp" | "emsp" | "thinsp" => ' ',
            "copy" => '©',
            "reg" => '®',
            "trade" => '™',
            "hellip" => '…',
            "mdash" => '—',
            "ndash" => '–',
            "middot" => '·',
            "times" => '×',
            "rarr" => '→',
            "larr" => '←',
            _ => return None,
        },
    };
    Some((ch, end + 1))
}

/// 一串 `*`、`_`、`~`：照两边挨着什么，看能不能起头、收尾。
fn mark(ch: char, len: usize, before: Option<char>, after: Option<char>) -> Piece {
    let blank = |side: Option<char>| side.is_none_or(char::is_whitespace);
    let sign =
        |side: Option<char>| side.is_some_and(|ch| !ch.is_alphanumeric() && !ch.is_whitespace());
    let left = !blank(after) && (!sign(after) || blank(before) || sign(before));
    let right = !blank(before) && (!sign(before) || blank(after) || sign(after));
    let (opens, closes) = match ch {
        // 夹在字中间的下划线不是记号
        '_' => (
            left && (!right || sign(before)),
            right && (!left || sign(after)),
        ),
        '~' => (left && len <= 2, right && len <= 2),
        _ => (left, right),
    };
    Piece::Mark {
        ch,
        len,
        opens,
        closes,
    }
}

/// 成对的记号去掉。
fn unmark(pieces: &mut [Piece]) {
    // 正常的标题没有这么多
    if pieces.len() > 400 {
        return;
    }
    let mut open: Vec<usize> = Vec::new();
    for at in 0..pieces.len() {
        let Piece::Mark {
            ch,
            len,
            opens,
            closes,
        } = pieces[at]
        else {
            continue;
        };
        let (whole, mut left) = (len, len);
        while closes && left > 0 {
            let found = open.iter().rposition(|&one| match pieces[one] {
                Piece::Mark {
                    ch: other,
                    len: other_len,
                    closes: both,
                    ..
                } => {
                    // 两头都行的，加起来是三的倍数的不配（`*a**b*`）
                    let odd = (both || opens)
                        && (other_len + whole).is_multiple_of(3)
                        && !(other_len.is_multiple_of(3) && whole.is_multiple_of(3));
                    other == ch && !odd && (ch != '~' || other_len == whole)
                }
                Piece::Text(_) => false,
            });
            let Some(found) = found else {
                break;
            };
            let Piece::Mark { len: other, .. } = &mut pieces[open[found]] else {
                break;
            };
            let used = (*other).min(left).min(2);
            *other -= used;
            left -= used;
            // 中间没配上的不算了
            open.truncate(found + usize::from(*other > 0));
        }
        if let Piece::Mark { len, .. } = &mut pieces[at] {
            *len = left;
        }
        if opens && left > 0 {
            open.push(at);
        }
    }
}

/// 一段 HTML 里的各个 `<h1>`～`<h6>`：第几级，里面的内容在哪。注释里的不算。
fn html_headings(html: &str) -> Vec<(u8, Range<usize>)> {
    let bytes = html.as_bytes();
    let (mut found, mut at) = (Vec::new(), 0);
    while let Some(next) = html[at..].find('<') {
        at += next;
        if html[at..].starts_with("<!--") {
            match html[at..].find("-->") {
                Some(end) => at += end + 3,
                None => break,
            }
            continue;
        }
        let level = match (bytes.get(at + 1), bytes.get(at + 2), bytes.get(at + 3)) {
            (Some(b'h' | b'H'), Some(level @ b'1'..=b'6'), Some(after))
                if *after == b'>' || after.is_ascii_whitespace() =>
            {
                level - b'0'
            }
            _ => {
                at += 1;
                continue;
            }
        };
        let Some(open) = html[at..].find('>') else {
            break;
        };
        let start = at + open + 1;
        // 没有收尾的到这一段的末尾
        let end = (html[start..].match_indices("</").map(|(at, _)| start + at))
            .find(|at| {
                let name = bytes.get(at + 2..at + 4);
                name.is_some_and(|name| name[0] | 0x20 == b'h' && name[1] == b'0' + level)
            })
            .unwrap_or(html.len());
        found.push((level, start..end));
        at = end.max(start);
    }
    found
}

/// 标签去掉、图片写说明、实体换回来。
fn html_words(html: &str) -> String {
    let (mut out, mut rest) = (String::new(), html);
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = match rest.strip_prefix("<!--") {
            Some(note) => note.find("-->").map(|end| end + 7),
            None => rest.find('>').map(|end| end + 1),
        };
        let Some(end) = end else {
            rest = "";
            break;
        };
        let tag = &rest[..end];
        let name = tag.trim_start_matches(['<', '/']);
        let is = |want: &str| {
            (name.get(..want.len())).is_some_and(|name| name.eq_ignore_ascii_case(want))
        };
        if is("img") {
            out.push_str(alt(tag));
        } else if is("br") {
            out.push(' ');
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    let (mut plain, mut rest) = (String::with_capacity(out.len()), out.as_str());
    while let Some(at) = rest.find('&') {
        plain.push_str(&rest[..at]);
        rest = &rest[at..];
        let (ch, len) = entity(rest).unwrap_or(('&', 1));
        plain.push(ch);
        rest = &rest[len..];
    }
    plain + rest
}

/// 标签里的 `alt="…"`。
fn alt(tag: &str) -> &str {
    let Some(at) = tag.to_ascii_lowercase().find(" alt=") else {
        return "";
    };
    let value = &tag[at + 5..];
    match value.chars().next() {
        Some(quote @ ('"' | '\'')) => value[1..].split(quote).next().unwrap_or_default(),
        _ => (value
            .split(|ch: char| ch.is_whitespace() || ch == '>')
            .next())
        .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(text: &str) -> Vec<(u8, String, u32)> {
        (of(text).into_iter())
            .map(|one| (one.level, one.text, one.line))
            .collect()
    }

    fn row(level: u8, text: &str, line: u32) -> (u8, String, u32) {
        (level, text.to_string(), line)
    }

    /// 排版用的库认出来的标题：第几级、在哪一行、字。
    fn reference(text: &str) -> Vec<(u8, u32, String)> {
        use markdown::mdast::Node;
        fn words(node: &Node, out: &mut String) {
            match node {
                Node::Text(text) => out.push_str(&text.value),
                Node::InlineCode(code) => out.push_str(&code.value),
                Node::Image(image) => out.push_str(&image.alt),
                Node::ImageReference(image) => out.push_str(&image.alt),
                Node::Break(_) => out.push(' '),
                Node::FootnoteReference(_) | Node::Html(_) => {}
                other => {
                    (other.children().into_iter().flatten()).for_each(|child| words(child, out))
                }
            }
        }
        fn visit(node: &Node, out: &mut Vec<(u8, u32, String)>) {
            let line = |at: &Option<markdown::unist::Position>| {
                at.as_ref().map_or(0, |at| at.start.line as u32)
            };
            match node {
                Node::Heading(heading) => {
                    let mut text = String::new();
                    (heading.children.iter()).for_each(|child| words(child, &mut text));
                    out.push((heading.depth, line(&heading.position), one_line(&text)));
                }
                Node::Html(html) => {
                    for (level, range) in html_headings(&html.value) {
                        let above = html.value[..range.start].matches('\n').count() as u32;
                        let text = one_line(&html_words(&html.value[range]));
                        out.push((level, line(&html.position) + above, text));
                    }
                }
                Node::Paragraph(_) => {}
                other => {
                    (other.children().into_iter().flatten()).for_each(|child| visit(child, out))
                }
            }
        }
        let root = markdown::to_mdast(text, &markdown::ParseOptions::gfm()).unwrap();
        let mut out = Vec::new();
        visit(&root, &mut out);
        out.retain(|one| !one.2.is_empty());
        out
    }

    /// 和排版用的库认的一样。
    fn same(text: &str) {
        let got: Vec<_> = (of(text).into_iter())
            .map(|one| (one.level, one.line, one.text))
            .collect();
        assert_eq!(got, reference(text), "{text}");
    }

    #[test]
    fn 和排版用的库认的一样() {
        for text in [
            "# a\n## b\n\nc\n-\n\nd\n=\ne\n",
            // 引用、列表：少写的 `>`、缩进不够的、编号打断不了段落
            "> a\nb\n===\n\n> c\n> ---\n",
            "- a\n  ===\n- b\n===\n\n1. # c\n   ## d\n\n   ### e\n2. f\n   ---\n",
            "a\n2. b\n---\n\na\n1. b\n---\n\na\n-\nb\n",
            "-   # a\n\n    ## b\n\n  ## c\n\n-\n  # d\n",
            "> - # a\n>   ## b\n> ## c\n\n- > # d\n  > ```\n  > # e\n  ## f\n",
            "10) # a\n\n    # b\n\n1234567890. # c\n",
            "-\t# a\n\n\t## b\n>\t# c\n",
            // 代码：缩进的、围栏的、没收尾的随外面一层结束
            "    # a\n\na\n    # b\n\n```\n# c\n~~~\n````\n# d\n",
            "~~~ a`b\n# c\n~~~\n``` a`b\n# d\n",
            "> ```\n> # a\n# b\n- ~~~\n  # c\n\n  # d\n# e\n",
            "   ```\n # a\n    ```\n  # b\n   ```\n# c\n",
            // HTML 块
            "<div>\n# a\n\n# b\n</div>\n# c\n\n<!-- x --> # d\n# e\n",
            "a\n<b>\n# c\n\n<b>\n# d\n\n<b>x</b>\n# e\n<i a='>'>\n# f\n",
            "<pre>\n# a\n\n# b\n</pre>\n# c\n<?x\n# d\n?>\n# e\n<!X\n>\n# f\n",
            "<h2>a</h2>\n<h3 id=x>b <i>c</i>\nd</h3><h4>e</h4>\n\n> <h5>f</h5>\n",
            "<script>\n<h1>a</h1>\n</script>\n<style>\n</STYLE>\n# b\n",
            // 分隔线、表格、链接的定义
            "***\n---\na\n***\nb\n- - -\nc\n--- -\n",
            "| a | b |\n| - | :-: |\n| 1 | 2 |\n---\n\n| a |\n| - | - |\n---\n",
            "a | b\n-|-\nc\n===\n# d\ne\n",
            "[a]: b\n===\n\n[a]: b\nc\n===\n\n[d][a]: e\n===\n",
            "# [A  b] 和 [c]\n## [x][a B] [a b][] [y][z]\n\n[a b]: https://a.b\n",
            // 行内
            "# a_b_c __d__ *e*f **g*h* ***i***\n# 2 * 3 * 4 _x _y_\n",
            "# [a *b*](c 'd)') [e][f] [g] [h](<i j>) ![k [l](m) n](o)\n[f]: x\n",
            "# `a`` b ``c`d`` \\`e\\` `` ` ``\n# &lt;b&gt; &nope; &#65;&#x42;\n",
            "# <https://a.b/c> <b title=\">\">x</b> a<b <!-- c -->d\n",
            "# a #\n# b#\n# c \\#\n#\td\n#\n## ##\n# e ## f ##\n",
            "**a**b\n===\n\n~~a~~ ~b~ ~~~c~~~ ~~d~\n---\n",
            "a  \nb\\\nc\n---\n",
        ] {
            same(text);
            same(&text.replace('\n', "\r\n"));
        }
    }

    #[test]
    fn 大文件一行行扫_不越来越慢() {
        let part = "## 标题 `x`\n\n- 一 **二** [三](x)\n  - 四\n\n```\n# 不是\n```\n\n| a | b |\n| - | - |\n\n";
        let start = std::time::Instant::now();
        assert_eq!(of(&part.repeat(20_000)).len(), MAX);
        for hard in [
            "a\n".repeat(500_000),
            "- ".repeat(500_000),
            format!("{}\n{}", "> ".repeat(100_000), "\n".repeat(200_000)),
            format!("{}\n{}", "- ".repeat(300), "\n".repeat(200_000)),
            format!("# {}", "[*`".repeat(200_000)),
            format!("# {}\n", "*a_b[".repeat(400)).repeat(300),
            "<h1>".repeat(200_000),
            "<h1>a</h1>".repeat(100_000),
            "<div>\n<!--".repeat(50_000),
        ] {
            let _ = of(&hard);
        }
        // 平方级的要几分钟
        assert!(start.elapsed().as_secs() < 30);
    }

    #[test]
    fn 井号式_下划线式_引用和列表里的() {
        let text = "# 部署说明 #\n\n准备\n===\n\n环境\n要求\n---\n\n> ## 引用里的\n\n- 一\n\n  ### 列表里的\n1. # 编号里的\n\n#不是标题\n####### 七个不是\n    # 缩进四格是代码\n";
        assert_eq!(
            listed(text),
            [
                row(1, "部署说明", 1),
                row(1, "准备", 3),
                row(2, "环境 要求", 6),
                row(2, "引用里的", 10),
                row(3, "列表里的", 14),
                row(1, "编号里的", 15),
            ]
        );
        assert_eq!(
            listed("a\r\n===\r\n\r\n## b\r\n"),
            [row(1, "a", 1), row(2, "b", 4)]
        );
    }

    #[test]
    fn 代码块_注释里的不算() {
        let text = "```sh\n# 注释\n```\n\n~~~\n## 也是\n```\n~~~\n\n<!--\n# 藏着的\n\n<h2>也藏着</h2>\n-->\n\n# 真的\n";
        assert_eq!(listed(text), [row(1, "真的", 16)]);
        // 没有收尾的代码块一直到末尾
        assert!(listed("```\n# a\n\n# b\n").is_empty());
    }

    #[test]
    fn front_matter_不算_行号照原文() {
        let text = "---\ntitle: 说明\n# 不是标题\n---\n# 一\n";
        assert_eq!(listed(text), [row(1, "一", 5)]);
        assert_eq!(split_front(text).1, "# 一\n");
        assert_eq!(
            listed("\u{feff}+++\r\na = 1\r\n+++\r\n\r\n# 二"),
            [row(1, "二", 5)]
        );
        // 没有收尾的、不在开头的是分隔线
        assert_eq!(split_front("---\na\n"), ("", "---\na\n"));
        assert_eq!(listed("\n---\n\na\n---\n"), [row(2, "a", 4)]);
        assert_eq!(split_front("----\na\n----\n").0, "");
    }

    #[test]
    fn 行内的记号去掉只留字() {
        let text = "## **用** [`fs.read`](a.md) 读 ![图](a.png) ~~旧~~ <b>粗</b> \\*星\\* &amp;[^1]\n\n[^1]: 注\n";
        assert_eq!(of(text)[0].text, "用 fs.read 读 图 旧 粗 *星* &");
        let long = format!("# {}", "长".repeat(TEXT_MAX + 5));
        assert_eq!(of(&long)[0].text.chars().count(), TEXT_MAX + 1);
    }

    #[test]
    fn 没有字的占着一个_写成_html_的作记号() {
        let text = "#\n\n<h1 align=\"center\">\n  <img src=\"a.png\" alt=\"标志\"><br>Kuai &amp; 友\n</h1>\n\n<p>\n<!-- <h2>不算</h2> --><H2>二</H2></p>\n\n### 三\n<header>\n";
        let got: Vec<_> = (of(text).into_iter())
            .map(|one| (one.nth, one.level, one.text, one.line, one.html))
            .collect();
        assert_eq!(
            got,
            [
                (1, 1, "标志 Kuai & 友".to_string(), 3, true),
                (2, 2, "二".to_string(), 8, true),
                (3, 3, "三".to_string(), 10, false),
            ]
        );
    }

    #[test]
    fn 写坏的不出错() {
        for text in [
            "",
            "#",
            "<h1",
            "<h1>",
            "<h1>没收尾",
            "<h2 alt=\"",
            "<h3><img alt='x",
            "---",
            "---\n",
            "\u{feff}",
            "<!-- <h1>a</h1>",
            "<h1>é</H1>",
        ] {
            let _ = of(text);
        }
        assert_eq!(of("<h1>没收尾")[0].text, "没收尾");
    }
}
