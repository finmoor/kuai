//! 写 Markdown：原文里碰巧像记号的字转义掉，表格。

/// 一段正文：字里、行首像记号的都转义。
pub fn escape(text: &str) -> String {
    escape_lead(&escape_inline(text))
}

/// 字里碰巧像记号的：强调、代码、标签、链接和图片（`[`）、删除线、实体（`&amp;`）、公式（`$`）。
pub fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        if matches!(
            ch,
            '*' | '_' | '`' | '<' | '\\' | '[' | ']' | '~' | '&' | '$'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// 行首像标题、引用、列表、分隔线的。
pub fn escape_lead(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for (at, line) in text.split('\n').enumerate() {
        if at > 0 {
            out.push('\n');
        }
        let lead = line.trim_start();
        let blank = &line[..line.len() - lead.len()];
        let digits = lead.bytes().take_while(u8::is_ascii_digit).count();
        // `1. `、`1) `，后面没字的也算
        let numbered = digits > 0
            && lead[digits..].starts_with(['.', ')'])
            && (lead[digits + 1..].is_empty() || lead[digits + 1..].starts_with([' ', '\t']));
        out.push_str(blank);
        if lead.starts_with(['#', '>', '+', '-', '=']) {
            out.push('\\');
            out.push_str(lead);
        } else if numbered {
            // `1. ` 写成 `1\. `
            out.push_str(&lead[..digits]);
            out.push('\\');
            out.push_str(&lead[digits..]);
        } else {
            out.push_str(lead);
        }
    }
    out
}

/// 一张表：头一行当表头。格子里的换行写成空格，`|` 转义。
pub fn table(rows: &[Vec<String>]) -> String {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return String::new();
    }
    let cell = |text: &str| escape(text).replace('|', "\\|").replace('\n', " ");
    let mut out = String::new();
    for (at, row) in rows.iter().enumerate() {
        out.push('|');
        for index in 0..width {
            let text = row.get(index).map_or("", String::as_str);
            out.push_str(&format!(" {} |", cell(text.trim())));
        }
        out.push('\n');
        if at == 0 {
            out.push('|');
            out.push_str(&" --- |".repeat(width));
            out.push('\n');
        }
    }
    out
}

/// 往 `out` 里加一块（前面空一行）；超过 `limit` 就不加了，返回 false。
pub fn push(out: &mut String, block: &str, limit: usize) -> bool {
    push_after(out, "\n\n", block, limit)
}

/// 同 [`push`]，和前一块之间隔的是 `gap`。
pub fn push_after(out: &mut String, gap: &str, block: &str, limit: usize) -> bool {
    if out.len() + block.len() + gap.len() > limit {
        return false;
    }
    if !out.is_empty() {
        out.push_str(gap);
    }
    out.push_str(block.trim_end());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 像记号的字转义_表格头一行当表头() {
        assert_eq!(escape("a*b_c"), "a\\*b\\_c");
        assert_eq!(
            escape("# 不是标题\n- 不是列表"),
            "\\# 不是标题\n\\- 不是列表"
        );
        assert_eq!(
            escape("![图](http://x/a.png) &amp; ~~删~~"),
            "!\\[图\\](http://x/a.png) \\&amp; \\~\\~删\\~\\~"
        );
        assert_eq!(
            escape("3) 三\n---\n4.5 元\n5."),
            "3\\) 三\n\\---\n4.5 元\n5\\."
        );
        let rows = vec![
            vec!["名称".to_string(), "数量".to_string()],
            vec!["a|b".to_string()],
        ];
        assert_eq!(
            table(&rows),
            "| 名称 | 数量 |\n| --- | --- |\n| a\\|b |  |\n"
        );
    }
}
