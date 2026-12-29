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
    let mut blocks = Vec::new();
    flatten(body, &mut blocks, 0);
    for node in blocks {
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
        plain: true,
        ..Preview::default()
    })
}

/// `node` 里的各块照先后排开：内容控件（`w:sdt`）、自定义标记、插入的修订只是套在外面的一层，里面的
/// 照样算；自动生成的目录不要（各节的标题正文里都有，页码在这里没有意义）。`depth`：套了几层，写坏的文件里
/// 套得太深的不要。
pub fn flatten<'a, 'i>(node: Node<'a, 'i>, blocks: &mut Vec<Node<'a, 'i>>, depth: usize) {
    if depth > 50 {
        return;
    }
    for child in node.children().filter(Node::is_element) {
        match child.tag_name().name() {
            "sdt" => {
                let contents = (all(child, "docPartGallery").next())
                    .and_then(|gallery| attr(&gallery, "val"))
                    == Some("Table of Contents");
                if !contents && let Some(content) = kid(child, "sdtContent") {
                    flatten(content, blocks, depth + 1);
                }
            }
            "customXml" | "ins" | "smartTag" => flatten(child, blocks, depth + 1),
            _ => blocks.push(child),
        }
    }
}

/// 不算在字里的：删掉的、移走的修订，同一个文本框为老版本另存的一份。
fn dropped(node: Node, top: Node) -> bool {
    (node.ancestors())
        .take_while(|above| *above != top)
        .any(|above| ["del", "moveFrom", "Fallback"].contains(&above.tag_name().name()))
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
/// `1`），认的是样式的名字（`heading 1`、`Title`、`List Bullet`）和样式里有没有编号；自己建的样式照
/// 它写的大纲级别，没写的看它基于哪个样式。
fn styles_of(styles: &str) -> HashMap<String, Style> {
    let mut found = HashMap::new();
    let Ok(doc) = parse(styles) else {
        return found;
    };
    let known: HashMap<&str, Node> = all(doc.root(), "style")
        .filter_map(|style| Some((attr(&style, "styleId")?, style)))
        .collect();
    for (id, style) in &known {
        let style = *style;
        let Some(name) = style_name(style) else {
            continue;
        };
        if let Some(level) = heading_of(style, &known) {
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

fn style_name(style: Node) -> Option<String> {
    let name = kid(style, "name").and_then(|name| attr(&name, "val"))?;
    Some(name.to_lowercase())
}

/// 段落属性里的大纲级别（从 1 起；「正文文本」写的是 9，不算）。
pub fn outline(props: Node) -> Option<usize> {
    let level = kid(props, "outlineLvl").and_then(|level| attr(&level, "val"))?;
    level.parse::<usize>().ok().map(|level| level + 1)
}

/// 样式是第几级标题：先看自己，再顺着它基于的样式往上看。
pub fn heading_of(style: Node, known: &HashMap<&str, Node>) -> Option<usize> {
    let mut at = style;
    // 写坏的文件里可能绕成圈
    for _ in 0..10 {
        let name = style_name(at).unwrap_or_default();
        let level = match name.strip_prefix("heading ") {
            Some(level) => level.trim().parse::<usize>().ok(),
            None if name == "title" => Some(1),
            None => kid(at, "pPr").and_then(outline),
        };
        if let Some(level) = level {
            return (1..=6).contains(&level).then_some(level);
        }
        let base = kid(at, "basedOn").and_then(|base| attr(&base, "val"))?;
        at = *known.get(base)?;
    }
    None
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
    // 段落自己写了大纲级别的也是标题
    let heading = match (props.and_then(outline), style) {
        (Some(level), _) => (level <= 6).then_some(level),
        (None, Some(Style::Heading(level))) => Some(*level),
        _ => None,
    };
    if let Some(level) = heading {
        let text = inline(node, false);
        let line = text.trim().replace('\n', " ");
        return match line.is_empty() {
            true => (String::new(), false),
            false => (format!("{} {line}", "#".repeat(level)), false),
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
    let mut last_paragraph = None;
    for run in node.descendants().filter(|run| named(run, "r")) {
        if dropped(run, node) {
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
        // 一段里套着的几个文本框：各占一行，不连成一串
        let paragraph = run.ancestors().find(|above| named(above, "p"));
        if last_paragraph.is_some() && last_paragraph != paragraph {
            spans.push((false, false, "\n".to_string()));
        }
        last_paragraph = paragraph;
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
        if dropped(child, node) {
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

/// 一张表：一行行的格子，格子里几段的用空格连着（套在里面的表也写成字）。横着合并的格子后面补上空的，
/// 各列才对得齐；竖着合并的，下面几行里本来就留着空格子。
fn table(node: Node) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    flatten(node, &mut rows, 0);
    (rows.into_iter())
        .filter(|row| named(row, "tr"))
        .map(|row| {
            let (mut line, mut cells) = (Vec::new(), Vec::new());
            flatten(row, &mut cells, 0);
            for cell in cells.into_iter().filter(|cell| named(cell, "tc")) {
                // 段落里还套着段落的（文本框）：外面那段的字里已经有了
                let nested = |paragraph: &Node| {
                    (paragraph.ancestors().skip(1))
                        .take_while(|above| *above != cell)
                        .any(|above| named(&above, "p"))
                };
                let parts: Vec<String> = all(cell, "p")
                    .filter(|paragraph| !nested(paragraph))
                    .map(|paragraph| text_of(paragraph).trim().to_string())
                    .filter(|text| !text.is_empty())
                    .collect();
                line.push(parts.join(" "));
                let span = kid(cell, "tcPr")
                    .and_then(|props| kid(props, "gridSpan"))
                    .and_then(|span| attr(&span, "val")?.parse::<usize>().ok())
                    .unwrap_or(1);
                line.resize(line.len() + span.clamp(1, 64) - 1, String::new());
            }
            line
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

    fn text_of(styles: &str, body: &str) -> String {
        let document = format!(r#"<w:document xmlns:w="w"><w:body>{body}</w:body></w:document>"#);
        let path = pack(
            "d.docx",
            &[
                ("word/styles.xml", styles),
                ("word/document.xml", &document),
            ],
        );
        let preview = crate::convert(&path, 1 << 20).unwrap();
        let _ = std::fs::remove_file(&path);
        preview.text
    }

    #[test]
    fn 自己建的样式_照大纲级别和它基于的样式认标题() {
        let styles = r#"<w:styles xmlns:w="w">
            <w:style w:styleId="2"><w:name w:val="heading 2"/></w:style>
            <w:style w:styleId="a5"><w:name w:val="章节"/><w:basedOn w:val="2"/></w:style>
            <w:style w:styleId="a6"><w:name w:val="附录"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            <w:style w:styleId="a7"><w:name w:val="题注"/><w:basedOn w:val="2"/>
                <w:pPr><w:outlineLvl w:val="9"/></w:pPr></w:style>
            <w:style w:styleId="x"><w:name w:val="圈"/><w:basedOn w:val="x"/></w:style></w:styles>"#;
        let line = |style: &str, text: &str| {
            format!(
                r#"<w:p><w:pPr><w:pStyle w:val="{style}"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
            )
        };
        let body = [
            line("a5", "一"),
            line("a6", "二"),
            line("a7", "三"),
            line("x", "四"),
        ]
        .concat();
        assert_eq!(text_of(styles, &body), "## 一\n\n# 二\n\n三\n\n四");
    }

    #[test]
    fn 合并的格子补齐_内容控件里的照算_目录不要_文本框只写一遍() {
        let cell = |text: &str| format!("<w:tc><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>");
        let body = format!(
            r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                <w:sdtContent><w:p><w:r><w:t>目录</w:t></w:r></w:p></w:sdtContent></w:sdt>
            <w:sdt><w:sdtContent><w:p><w:r><w:t>控件</w:t></w:r></w:p></w:sdtContent></w:sdt>
            <w:p><w:r><mc:AlternateContent xmlns:mc="mc"><mc:Choice><w:p><w:r><w:t>框</w:t></w:r></w:p></mc:Choice>
                <mc:Fallback><w:p><w:r><w:t>框</w:t></w:r></w:p></mc:Fallback></mc:AlternateContent></w:r>
                <w:r><w:pict><w:p><w:r><w:t>另一个</w:t></w:r></w:p></w:pict></w:r></w:p>
            <w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>合并</w:t></w:r></w:p></w:tc>{}</w:tr>
                <w:tr>{}{}{}</w:tr></w:tbl>"#,
            cell("丙"),
            cell("1"),
            cell("2"),
            cell("3")
        );
        assert_eq!(
            text_of("<w:styles xmlns:w=\"w\"/>", &body),
            "控件\n\n框  \n另一个\n\n| 合并 |  | 丙 |\n| --- | --- | --- |\n| 1 | 2 | 3 |"
        );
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
