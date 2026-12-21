//! `.docx` → Markdown：正文里的段落（标题、列表项照样式认，粗体、斜体留着）和表格，按原来的先后。
//! 字体、颜色、图片、页眉页脚、批注不带。

use std::collections::{HashMap, HashSet};

use fr_core::preview::{Format, Preview};
use roxmltree::Node;

use crate::md;
use crate::pack::{Fallible, Pack, all, attr, broken, kid, kids, named, parse};

pub fn convert(pack: &mut Pack, limit: usize) -> Fallible<Preview> {
    let styles = pack.read("word/styles.xml")?.unwrap_or_default();
    let numbering = pack.read("word/numbering.xml")?.unwrap_or_default();
    let book = Book {
        styles: styles_of(&styles),
        bullets: bullets(&numbering),
    };
    let text = pack.must("word/document.xml")?;
    let doc = parse(&text)?;
    let body = all(doc.root(), "body").next().ok_or_else(broken)?;
    let (mut out, mut cut, mut listed) = (String::new(), false, false);
    for node in body.children() {
        let (block, list) = if named(&node, "p") {
            paragraph(node, &book)
        } else if named(&node, "tbl") {
            (md::table(&table(node)), false)
        } else {
            continue;
        };
        if block.trim().is_empty() {
            continue;
        }
        // 连着的列表项之间不空行
        let gap = match listed && list {
            true => "\n",
            false => "\n\n",
        };
        if !md::push_after(&mut out, gap, &block, limit) {
            cut = true;
            break;
        }
        listed = list;
    }
    Ok(Preview {
        format: Format::Markdown,
        text: out,
        cut,
        ..Preview::default()
    })
}

/// 样式表、编号表里认段落要的。
struct Book {
    styles: HashMap<String, Style>,
    /// 哪些编号（`numId`）的哪一级是圆点（不是 1、2、3）
    bullets: HashSet<(String, usize)>,
}

enum Style {
    /// 第几级标题
    Heading(usize),
    /// 列表项：样式里定的编号（没有就照名字猜是不是带数字的）
    List { num: String, numbered: bool },
}

/// 样式表里哪些样式是标题、列表项：样式的编号 → 是什么。编号各语言的 Word 写法不一（`Heading1`、
/// `1`），认的是样式的名字（`heading 1`、`Title`、`List Bullet`）和样式里有没有编号。
fn styles_of(styles: &str) -> HashMap<String, Style> {
    let mut found = HashMap::new();
    let Ok(doc) = parse(styles) else {
        return found;
    };
    for style in all(doc.root(), "style") {
        let (Some(id), Some(name)) = (
            attr(&style, "styleId"),
            kid(style, "name").and_then(|name| attr(&name, "val")),
        ) else {
            continue;
        };
        let name = name.to_lowercase();
        let level = match name.strip_prefix("heading ") {
            Some(level) => level.trim().parse::<usize>().ok(),
            None if name == "title" => Some(1),
            None => None,
        };
        if let Some(level) = level.filter(|level| (1..=6).contains(level)) {
            found.insert(id.to_string(), Style::Heading(level));
            continue;
        }
        let num = kid(style, "pPr").and_then(num_of);
        if num.is_some() || name.starts_with("list bullet") || name.starts_with("list number") {
            let style = Style::List {
                num: num.map(|(num, _)| num).unwrap_or_default(),
                numbered: name.contains("number"),
            };
            found.insert(id.to_string(), style);
        }
    }
    found
}

/// 段落属性里的编号：`numId` 和第几级。`numId` 是 0 的是「不编号」。
fn num_of(props: Node) -> Option<(String, usize)> {
    let list = kid(props, "numPr")?;
    let num = kid(list, "numId").and_then(|num| attr(&num, "val"))?;
    let level = kid(list, "ilvl")
        .and_then(|level| attr(&level, "val"))
        .and_then(|level| level.parse::<usize>().ok())
        .unwrap_or(0);
    (num != "0").then(|| (num.to_string(), level))
}

/// 编号表里哪些编号的哪一级是圆点。
fn bullets(numbering: &str) -> HashSet<(String, usize)> {
    let mut found = HashSet::new();
    let Ok(doc) = parse(numbering) else {
        return found;
    };
    // 抽象编号 → 是圆点的各级
    let mut kinds: HashMap<&str, Vec<usize>> = HashMap::new();
    for one in all(doc.root(), "abstractNum") {
        let Some(id) = attr(&one, "abstractNumId") else {
            continue;
        };
        let levels = kids(one, "lvl")
            .filter(|level| {
                kid(*level, "numFmt").and_then(|format| attr(&format, "val")) == Some("bullet")
            })
            .filter_map(|level| attr(&level, "ilvl")?.parse::<usize>().ok())
            .collect();
        kinds.insert(id, levels);
    }
    for num in all(doc.root(), "num") {
        let (Some(id), Some(kind)) = (
            attr(&num, "numId"),
            kid(num, "abstractNumId").and_then(|kind| attr(&kind, "val")),
        ) else {
            continue;
        };
        for level in kinds.get(kind).into_iter().flatten() {
            found.insert((id.to_string(), *level));
        }
    }
    found
}

/// 一段：标题前面加 `#`，列表项前面加 `-` 或 `1.`（照层级缩进），别的是正文。第二项：是不是列表项。
fn paragraph(node: Node, book: &Book) -> (String, bool) {
    let props = kid(node, "pPr");
    let style = props
        .and_then(|props| kid(props, "pStyle"))
        .and_then(|style| attr(&style, "val"))
        .and_then(|style| book.styles.get(style));
    if let Some(Style::Heading(level)) = style {
        let text = inline(node, false);
        let line = text.trim().replace('\n', " ");
        return match line.is_empty() {
            true => (String::new(), false),
            false => (format!("{} {line}", "#".repeat(*level)), false),
        };
    }
    let text = inline(node, true);
    let text = text.trim();
    if text.is_empty() {
        return (String::new(), false);
    }
    // 段落自己写的编号在前，没有的照样式
    let own = props.and_then(|props| kid(props, "numPr")).is_some();
    let list = match (props.and_then(num_of), style) {
        (Some((num, level)), _) => Some((book.bullets.contains(&(num, level)), level)),
        // 段落写了「不编号」
        (None, _) if own => None,
        (None, Some(Style::List { num, numbered })) => Some(match num.is_empty() {
            true => (!numbered, 0),
            false => (book.bullets.contains(&(num.clone(), 0)), 0),
        }),
        _ => None,
    };
    if let Some((bullet, level)) = list {
        let mark = match bullet {
            true => "-",
            false => "1.",
        };
        let line = text.replace('\n', " ");
        return (format!("{}{mark} {line}", "   ".repeat(level.min(8))), true);
    }
    // 段里的换行：Markdown 要行尾两个空格才换
    (text.replace('\n', "  \n"), false)
}

/// 一段里的字，写成 Markdown：各个文字块连起来，制表符、换行照写；`marks` 时粗体、斜体带记号。删掉的
/// 修订（`w:del`）不算。
fn inline(node: Node, marks: bool) -> String {
    // 连着的、样子一样的文字块并成一截
    let mut spans: Vec<(bool, bool, String)> = Vec::new();
    for run in node.descendants().filter(|run| named(run, "r")) {
        if run.ancestors().any(|above| named(&above, "del")) {
            continue;
        }
        let mut text = String::new();
        for child in run.children().filter(Node::is_element) {
            match child.tag_name().name() {
                "t" => text.push_str(child.text().unwrap_or_default()),
                "tab" => text.push('\t'),
                "br" | "cr" => text.push('\n'),
                _ => {}
            }
        }
        if text.is_empty() {
            continue;
        }
        let on = |name: &'static str| {
            marks
                && kid(run, "rPr")
                    .and_then(|props| kid(props, name))
                    .is_some_and(|flag| !matches!(attr(&flag, "val"), Some("0" | "false")))
        };
        let (bold, italic) = (on("b"), on("i"));
        match spans.last_mut() {
            Some((b, i, last)) if *b == bold && *i == italic => last.push_str(&text),
            _ => spans.push((bold, italic, text)),
        }
    }
    let mut out = String::new();
    for (bold, italic, text) in spans {
        let core = text.trim();
        // 记号要贴着字才算数；两头是标点的不加（贴着标点的记号多数渲染不出来）
        let edge = |ch: Option<char>| ch.is_some_and(char::is_alphanumeric);
        let plain = !(bold || italic)
            || core.contains('\n')
            || !edge(core.chars().next())
            || !edge(core.chars().last());
        if plain {
            out.push_str(&md::escape_inline(&text));
            continue;
        }
        let mark = match (bold, italic) {
            (true, true) => "***",
            (true, false) => "**",
            _ => "*",
        };
        let lead = &text[..text.len() - text.trim_start().len()];
        let tail = &text[text.trim_end().len()..];
        out.push_str(lead);
        out.push_str(mark);
        out.push_str(&md::escape_inline(core));
        out.push_str(mark);
        out.push_str(tail);
    }
    md::escape_lead(&out)
}

/// 一段里的字，不带记号、不转义（表格的格子：转义由 [`md::table`] 做）。
fn text_of(node: Node) -> String {
    let mut out = String::new();
    for child in node.descendants() {
        if !child.is_element() {
            continue;
        }
        if child.ancestors().any(|above| named(&above, "del")) {
            continue;
        }
        match child.tag_name().name() {
            "t" => out.push_str(child.text().unwrap_or_default()),
            "tab" => out.push('\t'),
            "br" | "cr" => out.push('\n'),
            _ => {}
        }
    }
    out
}

/// 一张表：一行行的格子，格子里几段的用空格连着。
fn table(node: Node) -> Vec<Vec<String>> {
    kids(node, "tr")
        .map(|row| {
            kids(row, "tc")
                .map(|cell| {
                    let parts: Vec<String> = kids(cell, "p")
                        .map(|paragraph| text_of(paragraph).trim().to_string())
                        .filter(|text| !text.is_empty())
                        .collect();
                    parts.join(" ")
                })
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::pack::tests::pack;

    const STYLES: &str = r#"<w:styles xmlns:w="w">
        <w:style w:type="paragraph" w:styleId="1"><w:name w:val="heading 1"/></w:style>
        <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="Heading 2"/></w:style>
        <w:style w:type="paragraph" w:styleId="a"><w:name w:val="Normal"/></w:style>
        <w:style w:type="paragraph" w:styleId="ListNumber"><w:name w:val="List Number"/>
            <w:pPr><w:numPr><w:numId w:val="2"/></w:numPr></w:pPr></w:style></w:styles>"#;

    const NUMBERING: &str = r#"<w:numbering xmlns:w="w">
        <w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/></w:lvl>
            <w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum>
        <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum>
        <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
        <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;

    const DOCUMENT: &str = r#"<w:document xmlns:w="w"><w:body>
        <w:p><w:pPr><w:pStyle w:val="1"/></w:pPr><w:r><w:t>安装</w:t></w:r><w:r><w:t>说明</w:t></w:r></w:p>
        <w:p><w:r><w:t xml:space="preserve">第一行 a*b</w:t><w:br/><w:t>第二行</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>步骤</w:t></w:r></w:p>
        <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>下载</w:t></w:r></w:p>
        <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>解压</w:t></w:r>
            <w:del><w:r><w:delText>删掉的</w:delText><w:t>旧字</w:t></w:r></w:del></w:p>
        <w:p><w:pPr><w:pStyle w:val="ListNumber"/></w:pPr><w:r><w:t>运行</w:t></w:r></w:p>
        <w:p><w:r><w:t>先</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>备</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">份 </w:t></w:r>
            <w:r><w:rPr><w:b w:val="0"/><w:i/></w:rPr><w:t>再装</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>（可选）</w:t></w:r></w:p>
        <w:p/>
        <w:tbl><w:tr><w:tc><w:p><w:r><w:t>系统</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>版本</w:t></w:r></w:p></w:tc></w:tr>
            <w:tr><w:tc><w:p><w:r><w:t>Windows</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>11</w:t></w:r></w:p><w:p><w:r><w:t>以上</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
        <w:sectPr/></w:body></w:document>"#;

    #[test]
    fn 段落_标题_列表_表格_照先后写成_markdown() {
        let path = pack(
            "a.docx",
            &[
                ("word/styles.xml", STYLES),
                ("word/numbering.xml", NUMBERING),
                ("word/document.xml", DOCUMENT),
            ],
        );
        let preview = crate::convert(&path, 1 << 20).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(preview.format, fr_core::preview::Format::Markdown);
        assert_eq!(
            preview.text,
            "# 安装说明\n\n第一行 a\\*b  \n第二行\n\n## 步骤\n\n- 下载\n   - 解压\n1. 运行\n\n\
             先**备份** *再装*（可选）\n\n\
             | 系统 | 版本 |\n| --- | --- |\n| Windows | 11 以上 |"
        );
        assert!(!preview.cut);
    }

    #[test]
    fn 太长的只给前面的_不是这种格式的报错() {
        let path = pack(
            "b.docx",
            &[("word/styles.xml", STYLES), ("word/document.xml", DOCUMENT)],
        );
        let preview = crate::convert(&path, 20).unwrap();
        assert_eq!(preview.text, "# 安装说明");
        assert!(preview.cut);
        let _ = std::fs::remove_file(&path);
        let path = pack("c.docx", &[("other.xml", "<a/>")]);
        assert!(crate::convert(&path, 1 << 20).is_err());
        let _ = std::fs::remove_file(&path);
    }
}
