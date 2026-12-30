//! 终端里排好版的 Markdown（AI 程序画出来的答案）还原成 Markdown：程序不存原文、只画在屏幕上的（Claude Code、
//! Antigravity 的 `/btw`）靠它。照样子认：加粗、斜体、代码的颜色、标题、列表、引用、表格线。折行的接回去。
//!
//! 还原不了的：代码是哪种语言；没有颜色的代码块当成普通的几行。

use crate::mods::Span;
use crate::term_text::{cells, rejoin};

/// `rows`：画着答案的几行，左边的缩进、竖线去掉了；`cols`：这几行最多写得下几格。
pub fn markdown(rows: &[Vec<Span>], cols: usize) -> String {
    let rows: Vec<Row> = rows.iter().map(|spans| Row::new(spans)).collect();
    let lead = (rows.iter().filter(|row| !row.blank()))
        .map(|row| row.lead)
        .min()
        .unwrap_or(0);
    let mut blocks: Vec<Block> = Vec::new();
    for block in (rows.split(Row::blank)).flat_map(|block| parse(block, lead, cols)) {
        match (blocks.last_mut(), block) {
            // 代码里的空行
            (Some(Block::Code(last, solid)), Block::Code(more, too)) if *solid == too => {
                last.push(String::new());
                last.extend(more);
            }
            // 一列里隔着空行的几项
            (Some(Block::List(last)), Block::List(more)) if last[0].kin(&more[0]) => {
                last.extend(more)
            }
            (_, block) => blocks.push(block),
        }
    }
    let texts: Vec<String> = blocks.into_iter().map(Block::write).collect();
    texts.join("\n\n")
}

/// 去掉一行左边的 `count` 格。
pub fn indent(row: Vec<Span>, count: usize) -> Vec<Span> {
    let mut left = count;
    let mut out = Vec::with_capacity(row.len());
    for mut span in row {
        while left > 0 {
            let Some(c) = span.text.chars().next() else {
                break;
            };
            left = left.saturating_sub(crate::term_text::width(c));
            span.text.drain(..c.len_utf8());
        }
        if !span.text.is_empty() {
            out.push(span);
        }
    }
    out
}

struct Row {
    spans: Vec<Span>,
    text: String,
    lead: usize,
}

impl Row {
    fn new(spans: &[Span]) -> Row {
        let text: String = spans.iter().map(|span| span.text.as_str()).collect();
        Row {
            spans: spans.to_vec(),
            lead: text.len() - text.trim_start_matches(' ').len(),
            text: text.trim_end().to_string(),
        }
    }

    fn blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// 去掉开头 `count` 个字以后的几截。
    fn from(&self, count: usize) -> Vec<Span> {
        let mut left = count;
        let mut out = Vec::new();
        for span in &self.spans {
            let have = span.text.chars().count();
            if left >= have {
                left -= have;
                continue;
            }
            let text: String = span.text.chars().skip(left).collect();
            left = 0;
            out.push(Span {
                text,
                ..span.clone()
            });
        }
        if let Some(last) = out.last_mut() {
            last.text.truncate(last.text.trim_end().len());
        }
        out
    }

    fn inked(&self) -> impl Iterator<Item = &Span> {
        self.spans
            .iter()
            .filter(|span| !span.text.trim().is_empty())
    }

    /// 语法高亮的一行：有两种以上的颜色，或者一种颜色却不是整截的代码。
    fn painted(&self) -> bool {
        let mut colors: Vec<&str> = (self.inked())
            .map(|span| span.color.as_str())
            .filter(|color| !color.is_empty())
            .collect();
        colors.sort_unstable();
        colors.dedup();
        colors.len() > 1
    }
}

struct Item {
    lead: usize,
    /// `-`、`1.`
    mark: String,
    text: Vec<Span>,
}

impl Item {
    /// 都是编号的，或者都不是。
    fn kin(&self, other: &Item) -> bool {
        (self.mark == "-") == (other.mark == "-")
    }
}

enum Block {
    Heading(usize, Vec<Span>),
    Lines(Vec<Vec<Span>>),
    List(Vec<Item>),
    Quote(Vec<Vec<Span>>),
    /// 后一个：整段只有一种颜色（没写是哪种语言的）
    Code(Vec<String>, bool),
    Table(Vec<Vec<Vec<Span>>>),
    Rule,
}

/// 折行时右边留着的边
const MARGIN: usize = 4;

/// 引用左边的竖线
const BARS: [char; 3] = ['▎', '│', '▌'];

/// 中间没有空行的几行：多半是一块，一句话后面紧跟着列表的是两块。
fn parse(rows: &[Row], lead: usize, cols: usize) -> Vec<Block> {
    if rows.is_empty() {
        return Vec::new();
    }
    let block = block(rows, lead, cols);
    let listed = rows.iter().position(|row| mark(&row.text).is_some());
    match (block, listed) {
        (Block::Lines(_), Some(at)) if at > 0 => {
            let (said, list) = rows.split_at(at);
            vec![
                Block::Lines(join(said, cols)),
                Block::List(self::list(list, cols)),
            ]
        }
        (block, _) => vec![block],
    }
}

fn block(rows: &[Row], lead: usize, cols: usize) -> Block {
    if let Some(table) = table(rows) {
        return Block::Table(table);
    }
    if let [row] = rows {
        let text = row.text.trim();
        if text.chars().count() > 2 && text.chars().all(|c| matches!(c, '-' | '─' | '━')) {
            return Block::Rule;
        }
        if text.chars().count() < 200 && row.inked().all(|span| span.bold && span.color.is_empty())
        {
            let top = row.inked().all(|span| span.italic && span.underline)
                || row.inked().any(|span| !span.back.is_empty())
                || row.lead > lead
                    && row
                        .spans
                        .iter()
                        .any(|span| span.bold && span.text.starts_with(' '));
            return Block::Heading(if top { 1 } else { 2 }, plain(&row.from(row.lead)));
        }
    }
    let barred = |row: &Row| row.text.trim_start().starts_with(BARS);
    if rows.iter().all(barred) {
        let inside: Vec<Row> = (rows.iter())
            .map(|row| Row::new(&row.from(row.lead + 1)))
            .collect();
        return Block::Quote(join(&inside, cols));
    }
    if let Some(solid) = code(rows) {
        let left = rows.iter().map(|row| row.lead).min().unwrap_or(0);
        let lines = (rows.iter()).map(|row| row.text.chars().skip(left).collect());
        return Block::Code(lines.collect(), solid);
    }
    if mark(&rows[0].text).is_some() {
        return Block::List(list(rows, cols));
    }
    Block::Lines(join(rows, cols))
}

/// 一段都是代码：有高亮过的行，或者整段只有代码的那一种颜色（`true`）。
fn code(rows: &[Row]) -> Option<bool> {
    if rows.iter().any(|row| mark(&row.text).is_some()) {
        return None;
    }
    let mut inked = rows.iter().flat_map(Row::inked).peekable();
    let first = inked.peek().map(|span| span.color.clone());
    let solid =
        first.is_some_and(|color| !color.is_empty() && inked.all(|span| span.color == color));
    // 正文里也会有代码、链接几种颜色：高亮的还要没有中文的句子
    let prose = |row: &Row| {
        (row.spans.iter().filter(|span| span.color.is_empty()))
            .any(|span| span.text.contains(['，', '。', '、', '；']) || span.text.contains(". "))
    };
    let lit = || rows.iter().any(Row::painted) && !rows.iter().any(prose);
    (solid || lit()).then_some(solid)
}

/// 一行开头的列表记号：`-`、`1.`，和它后面的字从第几个字起。
fn mark(text: &str) -> Option<(String, usize)> {
    let lead = text.chars().take_while(|c| *c == ' ').count();
    let rest = &text[lead..];
    if let Some(bullet) = rest
        .chars()
        .next()
        .filter(|c| matches!(c, '-' | '•' | '◦' | '▪' | '*'))
    {
        let after = &rest[bullet.len_utf8()..];
        return after.starts_with(' ').then(|| ("-".to_string(), lead + 2));
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let dotted = (1..=3).contains(&digits) && rest[digits..].starts_with(". ");
    dotted.then(|| (rest[..=digits].to_string(), lead + digits + 2))
}

fn list(rows: &[Row], cols: usize) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut from = 0;
    while from < rows.len() {
        let (mark, at) = mark(&rows[from].text).unwrap_or_default();
        let more = (rows[from + 1..].iter())
            .take_while(|row| self::mark(&row.text).is_none())
            .count();
        let to = from + 1 + more;
        let mut lines = vec![Row::new(&rows[from].from(at))];
        lines.extend(
            rows[from + 1..to]
                .iter()
                .map(|row| Row::new(&row.from(row.lead))),
        );
        // 折下来的几行和头一行对齐：能写的窄了这么多
        let text = join(&lines, cols.saturating_sub(at)).join(&Span {
            text: " ".into(),
            ..Span::default()
        });
        out.push(Item {
            lead: rows[from].lead,
            mark,
            text,
        });
        from = to;
    }
    out
}

/// 折下来的行接回上一行。
fn join(rows: &[Row], cols: usize) -> Vec<Vec<Span>> {
    let mut out: Vec<Vec<Span>> = Vec::new();
    let (mut before, mut spaced) = (None, false);
    for row in rows {
        let spans = row.from(row.lead);
        let text = row.text.trim();
        let word = cells(text.split(' ').next().unwrap_or_default());
        // 再放一个词就写不下了，右边还留着一点边。没有空格的（中文）从中间断得开，不用整段都放得下
        let need = if text.is_ascii() { word } else { word.min(8) };
        let folded = before.is_some_and(|at: usize| {
            // 一截代码、粗体从中间断开的，剩得多也是折下来的
            let split = (out.last().and_then(|line| line.last()).zip(spans.first()))
                .is_some_and(|(a, b)| alike(a, b) && !alike(a, &Span::default()));
            at + 1 + need + MARGIN > cols || split && at * 2 > cols
        });
        match out.last_mut().filter(|_| folded) {
            Some(last) => glue(last, spans, spaced),
            None => out.push(spans),
        }
        // 代码里的空格正好在折行处：它还在，带着代码的样子
        spaced = (row.spans.last())
            .is_some_and(|span| span.text.ends_with(' ') && !alike(span, &Span::default()));
        before = Some(cells(&row.text));
    }
    out
}

/// `next` 接在 `line` 后面：两边都是宽字、标点的不加空格。`spaced`：原来就有一个空格。
fn glue(line: &mut Vec<Span>, next: Vec<Span>, spaced: bool) {
    let mut next = next.into_iter();
    let (Some(last), Some(first)) = (line.last_mut(), next.next()) else {
        return;
    };
    let mut seam = last
        .text
        .chars()
        .next_back()
        .map(String::from)
        .unwrap_or_default();
    let head: String = first.text.chars().take(1).collect();
    rejoin(&mut seam, &head, false, usize::MAX);
    let gap = spaced || seam.contains(' ');
    if alike(last, &first) {
        last.text.push_str(if gap { " " } else { "" });
        last.text.push_str(&first.text);
    } else {
        if gap {
            line.push(Span {
                text: " ".into(),
                ..Span::default()
            });
        }
        line.push(first);
    }
    line.extend(next);
}

fn alike(a: &Span, b: &Span) -> bool {
    (&a.color, a.bold, a.italic, a.strike) == (&b.color, b.bold, b.italic, b.strike)
}

/// 画着线的表格：每行几格。
fn table(rows: &[Row]) -> Option<Vec<Vec<Vec<Span>>>> {
    let line = |row: &Row| {
        let text = row.text.trim();
        text.contains(['─', '━']) && text.chars().all(|c| "─━┌┬┐├┼┤└┴┘ ".contains(c))
    };
    let ruled = rows.iter().any(line) && rows.iter().any(|row| !line(row));
    let boxed = (rows.iter().filter(|row| !line(row))).all(|row| row.text.contains('│'));
    if !ruled || !boxed {
        return None;
    }
    let framed = rows[0].text.trim_start().starts_with('┌');
    let mut out: Vec<Vec<Vec<Span>>> = Vec::new();
    // 有外框的：两道线之间是一行，格子里可以折成几行
    let mut fresh = true;
    for row in rows {
        if line(row) {
            fresh = true;
            continue;
        }
        let cells = columns(row, framed);
        let folds = match framed {
            true => !fresh,
            false => !fresh && cells.first().is_some_and(Vec::is_empty),
        };
        fresh = false;
        match out.last_mut().filter(|_| folds) {
            Some(last) => {
                for (cell, more) in last.iter_mut().zip(cells) {
                    match (cell.is_empty(), more.is_empty()) {
                        (_, true) => {}
                        (true, false) => *cell = more,
                        (false, false) => glue(cell, more, false),
                    }
                }
            }
            None => out.push(cells),
        }
    }
    Some(out)
}

/// 一行照 `│` 分成几格，两头的空白去掉。
fn columns(row: &Row, framed: bool) -> Vec<Vec<Span>> {
    let mut out: Vec<Vec<Span>> = vec![Vec::new()];
    for span in &row.spans {
        for (at, part) in span.text.split('│').enumerate() {
            if at > 0 {
                out.push(Vec::new());
            }
            if let Some(cell) = out.last_mut().filter(|_| !part.is_empty()) {
                cell.push(Span {
                    text: part.to_string(),
                    ..span.clone()
                });
            }
        }
    }
    if framed && out.len() > 2 {
        out.remove(0);
        out.pop();
    }
    for cell in &mut out {
        trim(cell);
    }
    out
}

fn trim(spans: &mut Vec<Span>) {
    while let Some(first) = spans.first_mut() {
        first.text = first.text.trim_start().to_string();
        if !first.text.is_empty() {
            break;
        }
        spans.remove(0);
    }
    while let Some(last) = spans.last_mut() {
        last.text.truncate(last.text.trim_end().len());
        if !last.text.is_empty() {
            break;
        }
        spans.pop();
    }
}

/// 标题里的字：不再写加粗、斜体。
fn plain(spans: &[Span]) -> Vec<Span> {
    let mut out: Vec<Span> = (spans.iter())
        .map(|span| Span {
            text: span.text.clone(),
            color: span.color.clone(),
            ..Span::default()
        })
        .collect();
    trim(&mut out);
    out
}

impl Block {
    fn write(self) -> String {
        match self {
            Block::Heading(level, text) => format!("{} {}", "#".repeat(level), inline(&text)),
            Block::Lines(lines) => lines
                .iter()
                .map(|line| inline(line))
                .collect::<Vec<_>>()
                .join("  \n"),
            Block::Quote(lines) => {
                let lines: Vec<String> = (lines.into_iter())
                    // 引用里的字整段都是斜的
                    .map(|line| {
                        let slant = line
                            .iter()
                            .all(|span| span.italic || span.text.trim().is_empty());
                        let line = line.into_iter().map(|span| Span {
                            italic: span.italic && !slant,
                            ..span
                        });
                        format!("> {}", inline(&line.collect::<Vec<_>>()))
                    })
                    .collect();
                lines.join("  \n")
            }
            Block::Code(lines, _) => {
                let fence = match lines.iter().any(|line| line.contains("```")) {
                    true => "````",
                    false => "```",
                };
                format!("{fence}\n{}\n{fence}", lines.join("\n"))
            }
            Block::List(items) => {
                // 外面几层各在第几格、记号占几格
                let mut outer: Vec<(usize, usize)> = Vec::new();
                let mut lines = Vec::new();
                for item in items {
                    while outer.last().is_some_and(|(lead, _)| *lead >= item.lead) {
                        outer.pop();
                    }
                    let indent: usize = outer.iter().map(|(_, wide)| wide).sum();
                    lines.push(format!(
                        "{}{} {}",
                        " ".repeat(indent),
                        item.mark,
                        inline(&item.text)
                    ));
                    outer.push((item.lead, item.mark.len() + 1));
                }
                lines.join("\n")
            }
            Block::Table(rows) => {
                let wide = rows.iter().map(Vec::len).max().unwrap_or(0);
                let mut lines = Vec::new();
                for (at, row) in rows.iter().enumerate() {
                    let cell = |n: usize| {
                        let text = row.get(n).map(|cell| match at {
                            // 表头本来就画成粗的
                            0 => inline(&plain(cell)),
                            _ => inline(cell),
                        });
                        text.unwrap_or_default().replace('|', "\\|")
                    };
                    let cells: Vec<String> = (0..wide).map(cell).collect();
                    lines.push(format!("| {} |", cells.join(" | ")));
                    if at == 0 {
                        lines.push(format!("|{}", " --- |".repeat(wide)));
                    }
                }
                lines.join("\n")
            }
            Block::Rule => "---".into(),
        }
    }
}

/// 一行字：加粗、斜体、删除线、代码（正文里上了色、又不是加粗、带下划线的）。
fn inline(spans: &[Span]) -> String {
    let mut out = String::new();
    let mut merged: Vec<Span> = Vec::new();
    for span in spans {
        match merged.last_mut().filter(|last| alike(last, span)) {
            Some(last) => last.text.push_str(&span.text),
            None => merged.push(span.clone()),
        }
    }
    for span in merged {
        let text = span.text.trim();
        if text.is_empty() {
            out.push_str(&span.text);
            continue;
        }
        let lead = &span.text[..span.text.len() - span.text.trim_start().len()];
        let tail = &span.text[span.text.trim_end().len()..];
        let coded = !span.color.is_empty() && span.color != "text" && span.color != "muted";
        let marks = [("**", span.bold), ("*", span.italic), ("~~", span.strike)];
        let marks: Vec<&str> = (marks.iter().filter(|(_, on)| *on))
            .map(|(mark, _)| *mark)
            .collect();
        let open: String = marks.concat();
        let shut: String = marks.iter().rev().copied().collect();
        let text = match coded {
            true if text.contains('`') => format!("`` {text} ``"),
            true => format!("`{text}`"),
            false => escape(text),
        };
        out.push_str(&format!("{lead}{open}{text}{shut}{tail}"));
    }
    out.trim_end().to_string()
}

/// 会当成 Markdown 记号的几个字。单词中间的 `_` 不用管。
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    for (at, &c) in chars.iter().enumerate() {
        let edge = || {
            let near = |at: Option<usize>| {
                at.and_then(|at| chars.get(at))
                    .is_some_and(|c| c.is_alphanumeric())
            };
            !(near(at.checked_sub(1)) && near(Some(at + 1)))
        };
        if matches!(c, '*' | '`' | '<') || c == '_' && edge() {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Sample {
        cols: usize,
        rows: Vec<Vec<Span>>,
    }

    fn sample(text: &str) -> String {
        let sample: Sample = serde_json::from_str(text).unwrap();
        markdown(&sample.rows, sample.cols)
    }

    #[test]
    fn claude_code_画的答案_还原成_markdown() {
        assert_eq!(
            sample(include_str!("../samples/aside-claude.json")),
            r#"# 一级标题

第一段有 **加粗**、*斜体*、`inline_code` 和 链接 (https://example.com/a)，还有 `路径/带 空格.ts`。这一段写得很长，长到一定会折行，好看折行以后怎么接回去，英文 words that wrap across the edge of the terminal 也在里面，再加一些 `code that may wrap somewhere` 的内容。

## 二级标题

- 第一项，**重点**
- 第二项很长很长，长到会折到下一行去，这样就能看到续行缩进了多少格，再写一点点凑够长度，应该差不多够了吧
  - 嵌套项
    - 再嵌套

1. 步骤一
2. 步骤二

```
export function bucket(rows: Row[]) {
  // 注释

  return rows.map((row) => row.units);
}
```

```
没有语言的代码
```

> 引用一句  
> 第二句

| 列 | 含义 | 说明 |
| --- | --- | --- |
| `start` | **起点** | 时间 |
| units | 用量 | 这一格写得很长很长，长到表格在窄窗口里要折行才放得下，看看是怎么折的，再长一点 |

---

最后一段。

- [ ] 待办
- [x] 完成"#
        );
    }

    #[test]
    fn antigravity_画的答案_还原成_markdown() {
        assert_eq!(
            sample(include_str!("../samples/aside-agy.json")),
            r#"# Markdown Formatting Demo

This demonstration showcases **rich markdown formatting** designed to verify how *various inline styles* and structural elements render together cleanly in a terminal or editor view. Developers often reference `renderMarkdown()` when inspecting output layout, and you can review the full specification at **Example Docs** https://example.com/a to confirm that every element displays as expected.

## Lists and Code Examples

- Primary item one
  - Nested child item A
  - Nested child item B
- Primary item two

1. First numbered step
2. Second numbered step

```
const greeting: string = "Hello";

const target: string = "World";
console.log(`${greeting}, ${target}!`);
```

> Good formatting makes technical documentation easier to scan and understand.

| Feature | Example | Status |
| --- | --- | --- |
| Inline code | `const x = 1` | Ready |
| Bold text | Strong emphasis | Ready |"#
        );
    }

    #[test]
    fn 正文里的记号_写成原样() {
        let row = |text: &str| {
            vec![Span {
                text: text.into(),
                ..Span::default()
            }]
        };
        assert_eq!(
            markdown(&[row("2 * 3 <b> snake_case _x_")], 80),
            r"2 \* 3 \<b> snake_case \_x\_"
        );
        // 没写满的一行后面不是折行
        assert_eq!(
            markdown(&[row("第一行"), row("第二行")], 80),
            "第一行  \n第二行"
        );
        assert_eq!(markdown(&[], 80), "");
    }
}
