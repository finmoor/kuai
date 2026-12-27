//! 回答里夹着的标记（`:codex-file-citation{path="…"}` 这类）：Codex 自己的界面画成别的样子，不给人看原文。
//! 照它的画法换成 Markdown：
//!
//! - `:codex-file-citation{path="…"}`：指着一个文件，换成链接
//! - `:codex-followup[接着做什么]{…}`：只留方括号里的字
//! - `::code-comment{title="…" body="…" file="…" start=3}`：评审写的一条，换成列表里的一项
//! - `::git-stage{…}`、`::git-push{…}`、`::browser-complete{…}`：做完了一步的记号，去掉
//!
//! 别的照原样；代码里的不动。

use std::borrow::Cow;

/// 一个标记：名字、方括号里的字、各个属性，后面还有什么。
struct Mark<'a> {
    name: &'a str,
    label: &'a str,
    fields: Vec<(&'a str, String)>,
    rest: &'a str,
}

impl Mark<'_> {
    fn field(&self, name: &str) -> &str {
        (self.fields.iter())
            .find(|(key, _)| *key == name)
            .map_or("", |(_, value)| value.trim())
    }

    fn number(&self, name: &str) -> Option<u64> {
        self.field(name).trim_start_matches(['P', 'p']).parse().ok()
    }
}

/// `text` 开头是一个标记就拆开。`escaped`：引号里的 `\"` 是一个引号；文件路径里的反斜杠是它自己。
fn mark(text: &str, escaped: bool) -> Option<Mark<'_>> {
    let named = text.trim_start_matches(':');
    if !(1..=3).contains(&(text.len() - named.len())) {
        return None;
    }
    let word = |text: &str| {
        text.find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .unwrap_or(text.len())
    };
    let (name, mut rest) = named.split_at(word(named));
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let mut label = "";
    if name == "codex-followup" {
        let inside = rest.strip_prefix('[')?;
        let end = inside.find("]{")?;
        (label, rest) = (&inside[..end], &inside[end + 1..]);
        if label.contains('\n') {
            return None;
        }
    }
    rest = rest.strip_prefix('{')?;
    let mut fields = Vec::new();
    loop {
        rest = rest.trim_start_matches([' ', '\t']);
        if let Some(rest) = rest.strip_prefix('}') {
            return Some(Mark {
                name,
                label,
                fields,
                rest,
            });
        }
        let (key, value) = rest.split_at(word(rest));
        let value = value.trim_start().strip_prefix('=')?.trim_start();
        if key.is_empty() {
            return None;
        }
        let quote = value.chars().next()?;
        if quote != '"' && quote != '\'' {
            let end = value.find([' ', '\t', '}', '\n'])?;
            fields.push((key, value[..end].to_string()));
            rest = &value[end..];
            continue;
        }
        let mut read = String::new();
        let mut chars = value.char_indices().skip(1).peekable();
        rest = loop {
            let (at, c) = chars.next()?;
            match c {
                '\n' => return None,
                '\\' if escaped && chars.peek().is_some_and(|(_, next)| *next == quote) => {
                    chars.next();
                    read.push(quote);
                }
                c if c == quote => break &value[at + 1..],
                c => read.push(c),
            }
        };
        fields.push((key, read));
    }
}

/// Markdown 里当普通的字：前面加反斜杠。
fn plain(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if matches!(c, '\\' | '[' | ']' | '*' | '_' | '`' | '<' | '>' | '~') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// 指着一个文件（或网址）的链接，写着的是文件名。
fn link(path: &str) -> String {
    if path.starts_with("https://") || path.starts_with("http://") {
        return format!("<{path}>");
    }
    let path = path.replace('\\', "/");
    let name = (path.trim_end_matches('/').rsplit('/').next()).unwrap_or(&path);
    // 路径照字面写着，链接里的 `%20`、`#L3` 有别的意思
    let target = path
        .replace(['<', '>'], "")
        .replace('%', "%25")
        .replace('#', "%23");
    format!("[{}](<{target}>)", plain(name))
}

/// 换成什么；不认得的是 None，照原样。
fn shown(mark: &Mark) -> Option<String> {
    match mark.name {
        "codex-file-citation" => {
            let path = mark.field("path");
            (!path.is_empty()).then(|| link(path))
        }
        "codex-followup" => (!mark.label.trim().is_empty()).then(|| mark.label.trim().to_string()),
        "code-comment" => {
            let (title, body) = (mark.field("title"), mark.field("body"));
            let file = mark.field("file").replace('\\', "/");
            if title.is_empty() || body.is_empty() || file.is_empty() {
                return None;
            }
            let title = match mark.number("priority") {
                Some(level) if level <= 3 && !title.starts_with('[') => {
                    format!("[P{level}] {title}")
                }
                _ => title.to_string(),
            };
            let start = mark.number("start").unwrap_or(1).max(1);
            let place = match mark.number("end") {
                Some(end) if end > start => format!("{start}-{end}"),
                _ => start.to_string(),
            };
            let link = link(&format!("{file}:{start}")).replacen(
                &format!(":{start}]"),
                &format!(":{place}]"),
                1,
            );
            Some(format!("- **{}** — {link}\n  {body}", plain(&title)))
        }
        "browser-complete" => Some(String::new()),
        name if name.starts_with("git-") => Some(String::new()),
        _ => None,
    }
}

/// 一行里的标记换掉；没有的是 None。
fn line(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    let mut changed = false;
    while let Some(at) = rest.find([':', '`']) {
        let (before, here) = rest.split_at(at);
        out.push_str(before);
        // 行内代码整段照抄；没有收尾的反引号就是个普通的字
        if here.starts_with('`') {
            let ticks = here.len() - here.trim_start_matches('`').len();
            let (open, inside) = here.split_at(ticks);
            let mut from = 0;
            let close = loop {
                let Some(found) = inside[from..].find('`').map(|at| from + at) else {
                    break None;
                };
                let run = inside[found..].len() - inside[found..].trim_start_matches('`').len();
                if run == ticks {
                    break Some(found + run);
                }
                from = found + run;
            };
            let end = ticks + close.unwrap_or(0);
            out.push_str(&here[..end.max(open.len())]);
            rest = &here[end.max(open.len())..];
            continue;
        }
        let citation = here
            .trim_start_matches(':')
            .starts_with("codex-file-citation");
        let found = mark(here, !citation).or_else(|| mark(here, citation));
        match found.and_then(|mark| Some((shown(&mark)?, mark.rest))) {
            Some((text, after)) if !before.ends_with('\\') => {
                out.push_str(&text);
                rest = after;
                changed = true;
            }
            _ => {
                let colons = here.len() - here.trim_start_matches(':').len();
                out.push_str(&here[..colons]);
                rest = &here[colons..];
            }
        }
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// 给人看的回答：标记换成链接、列表，只是记号的去掉。
pub fn readable(text: &str) -> Cow<'_, str> {
    const MARKS: [&str; 5] = [
        ":codex-file-citation{",
        ":codex-followup[",
        "::code-comment{",
        "::git-",
        "::browser-complete{",
    ];
    if !MARKS.iter().any(|mark| text.contains(mark)) {
        return Cow::Borrowed(text);
    }
    let mut out: Vec<Cow<str>> = Vec::new();
    // 在一段代码里：开头那几个 ``` 是什么字、几个
    let mut fence: Option<(char, usize)> = None;
    for row in text.split('\n') {
        let head = row.trim_start();
        let sign = head.chars().next().filter(|c| matches!(c, '`' | '~'));
        let count = sign.map_or(0, |sign| head.chars().take_while(|c| *c == sign).count());
        match fence {
            Some((open, least)) => {
                let closes = sign == Some(open) && count >= least;
                if closes && head[count..].trim().is_empty() {
                    fence = None;
                }
                out.push(row.into());
            }
            None if count >= 3 => {
                fence = sign.map(|sign| (sign, count));
                out.push(row.into());
            }
            None => match line(row) {
                // 一行只有记号：整行去掉，前后的空行并成一行
                Some(row) if row.trim().is_empty() => {
                    while out.last().is_some_and(|row| row.trim().is_empty()) {
                        out.pop();
                    }
                }
                Some(row) => out.push(row.trim_end().to_string().into()),
                None => out.push(row.into()),
            },
        }
    }
    Cow::Owned(out.join("\n").trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 指着文件的换成链接() {
        let text = "图也准备好了。\n\n:codex-file-citation{path=\"C:/work/app/output/安装 图.pdf\" purpose=\"output\"}\n\n检查过了。";
        assert_eq!(
            readable(text),
            "图也准备好了。\n\n[安装 图.pdf](<C:/work/app/output/安装 图.pdf>)\n\n检查过了。"
        );
        for (from, to) in [
            (
                r#"见 :codex-file-citation{path="C:\work\a_b.md"}。"#,
                r"见 [a\_b.md](<C:/work/a_b.md>)。",
            ),
            (
                ":codex-file-citation{path='/srv/app/main.rs:12'} 里",
                "[main.rs:12](</srv/app/main.rs:12>) 里",
            ),
            (
                r#":codex-file-citation{path="https://a.example/doc?id=1"}"#,
                "<https://a.example/doc?id=1>",
            ),
            (
                ":codex-file-citation{path='/srv/100%20/C#.md'}",
                "[C#.md](</srv/100%2520/C%23.md>)",
            ),
            // 反斜杠收尾的目录
            (
                r#":codex-file-citation{path="C:\out\" purpose="output"}"#,
                "[out](<C:/out/>)",
            ),
        ] {
            assert_eq!(readable(from), to);
        }
    }

    #[test]
    fn 评审的一条换成列表_记号去掉_只剩方括号里的字() {
        let comment = r#"::code-comment{title="少判断了空的" body="会 \"panic\"。" file="C:\app\src\main.rs" start=10 end=12 priority=1}"#;
        assert_eq!(
            readable(comment),
            "- **\\[P1\\] 少判断了空的** — [main.rs:10-12](<C:/app/src/main.rs:10>)\n  会 \"panic\"。"
        );
        let done =
            "做完了。\n\n::git-stage{cwd=\"/srv/app\"}\n::git-commit{cwd=\"/srv/app\"}\n\n下一步。";
        assert_eq!(readable(done), "做完了。\n\n下一步。");
        assert_eq!(readable("::browser-complete{title=\"看完了\"}"), "");
        assert_eq!(
            readable("要不要 :codex-followup[补上测试]{prompt=\"补上测试\"}？"),
            "要不要 补上测试？"
        );
    }

    #[test]
    fn 代码里的_不认得的_没写完的照原样() {
        for text in [
            "写成 `:codex-file-citation{path=\"a.md\"}`",
            "``` text\n:codex-file-citation{path=\"a.md\"}\n```",
            "写成 ``a ` :codex-file-citation{path=\"a.md\"}``",
            ":codex-file-citation{path=\"a.md",
            ":codex-file-citation{path=\"\"}",
            "std::git-x::new() 和 ::other{a=1}",
            "没有标记的 12:30",
        ] {
            assert_eq!(readable(text), text);
        }
        // 前面有一个没收尾的反引号
        assert_eq!(
            readable("a ` b :codex-file-citation{path=\"/x/a.md\"}"),
            "a ` b [a.md](</x/a.md>)"
        );
    }
}
