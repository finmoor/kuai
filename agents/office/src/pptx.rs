//! `.pptx` → Markdown：照放映的先后一页一节，标题当小节的名字，别的文字框一段一行（有层级的照层级
//! 缩进），表格照表格。图片、备注、动画不带。

use fr_core::preview::{Format, Preview};
use roxmltree::Node;

use crate::md;
use crate::pack::{Fallible, Pack, all, attr, kid, kids, named, parse, rels};

pub fn convert(pack: &mut Pack, limit: usize) -> Fallible<Preview> {
    let deck = pack.must("ppt/presentation.xml")?;
    let links = (pack.read("ppt/_rels/presentation.xml.rels")?)
        .map(|text| rels(&text, "ppt"))
        .unwrap_or_default();
    let doc = parse(&deck)?;
    let paths: Vec<String> = all(doc.root(), "sldId")
        .filter_map(|slide| {
            attr(&slide, "id")
                .filter(|id| id.starts_with("rId"))
                .or_else(|| {
                    // `id` 是页的编号，关系的编号在 `r:id` 上：两个属性去掉前缀同名，取像关系编号的那个
                    (slide.attributes())
                        .filter(|attribute| attribute.name() == "id")
                        .map(|attribute| attribute.value())
                        .find(|value| links.iter().any(|(link, _)| link == value))
                })
        })
        .filter_map(|id| links.iter().find(|(link, _)| link == id))
        .map(|(_, path)| path.clone())
        .collect();
    let (mut out, mut cut, mut shown) = (String::new(), false, 0);
    for (index, path) in paths.iter().enumerate() {
        let Some(text) = pack.read(path)? else {
            continue;
        };
        if !md::push(&mut out, &slide(&text, index + 1)?, limit) {
            cut = true;
            break;
        }
        shown = index as u32 + 1;
    }
    let pages = paths.len() as u32;
    Ok(Preview {
        format: Format::Markdown,
        text: out,
        cut,
        pages,
        pages_shown: if cut { shown } else { pages },
        plain: true,
        ..Preview::default()
    })
}

/// 一页：`## 3 · 标题`，下面是各个文字框、表格。
fn slide(text: &str, number: usize) -> Fallible<String> {
    let doc = parse(text)?;
    let (mut title, mut blocks) = (String::new(), Vec::<String>::new());
    for shape in doc.root().descendants() {
        if named(&shape, "sp") {
            let kind = all(shape, "ph")
                .next()
                .and_then(|holder| attr(&holder, "type"));
            let Some(body) = kid(shape, "txBody") else {
                continue;
            };
            if matches!(kind, Some("title" | "ctrTitle")) && title.is_empty() {
                let lines: Vec<String> = kids(body, "p").map(line).collect();
                title = lines.join(" ").trim().to_string();
                continue;
            }
            // 页码、日期、页脚
            if matches!(kind, Some("sldNum" | "dt" | "ftr")) {
                continue;
            }
            let lines: Vec<String> = kids(body, "p")
                .filter_map(|paragraph| {
                    let text = line(paragraph);
                    let text = text.trim();
                    if text.is_empty() {
                        return None;
                    }
                    let level = kid(paragraph, "pPr")
                        .and_then(|props| attr(&props, "lvl"))
                        .and_then(|level| level.parse::<usize>().ok())
                        .unwrap_or(0);
                    Some(format!(
                        "{}- {}",
                        "  ".repeat(level.min(8)),
                        md::escape(text)
                    ))
                })
                .collect();
            if !lines.is_empty() {
                blocks.push(lines.join("\n"));
            }
        } else if named(&shape, "tbl") {
            let rows: Vec<Vec<String>> = kids(shape, "tr")
                .map(|row| {
                    kids(row, "tc")
                        .map(|cell| {
                            let parts: Vec<String> = all(cell, "p")
                                .map(|paragraph| line(paragraph).trim().to_string())
                                .filter(|text| !text.is_empty())
                                .collect();
                            parts.join(" ")
                        })
                        .collect()
                })
                .collect();
            blocks.push(md::table(&rows));
        }
    }
    let head = match title.is_empty() {
        true => format!("## {number}"),
        false => format!("## {number} · {}", md::escape(&title)),
    };
    let mut out = head;
    for block in blocks {
        out.push_str("\n\n");
        out.push_str(block.trim_end());
    }
    Ok(out)
}

/// 一段里的字（换行写成空格）。
fn line(paragraph: Node) -> String {
    let mut out = String::new();
    for child in paragraph.descendants() {
        match child.tag_name().name() {
            "t" if child.is_element() => out.push_str(child.text().unwrap_or_default()),
            "br" if child.is_element() => out.push(' '),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::pack::tests::pack;

    const DECK: &str = r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst>
        <p:sldId id="256" r:id="rId3"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst></p:presentation>"#;
    const RELS: &str = r#"<Relationships><Relationship Id="rId1" Target="slideMasters/slideMaster1.xml"/>
        <Relationship Id="rId2" Target="slides/slide1.xml"/><Relationship Id="rId3" Target="slides/slide2.xml"/></Relationships>"#;
    const FIRST: &str = r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>
        <p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>季度</a:t></a:r><a:r><a:t>总结</a:t></a:r></a:p></p:txBody></p:sp>
        <p:sp><p:nvSpPr><p:nvPr><p:ph idx="1"/></p:nvPr></p:nvSpPr><p:txBody>
            <a:p><a:r><a:t>收入增长</a:t></a:r></a:p><a:p><a:pPr lvl="1"/><a:r><a:t>线上 +12%</a:t></a:r></a:p><a:p/></p:txBody></p:sp>
        <p:sp><p:nvSpPr><p:nvPr><p:ph type="sldNum"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>2</a:t></a:r></a:p></p:txBody></p:sp>
        </p:spTree></p:cSld></p:sld>"#;
    const SECOND: &str = r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>
        <p:graphicFrame><a:graphic><a:graphicData><a:tbl>
            <a:tr><a:tc><a:txBody><a:p><a:r><a:t>区域</a:t></a:r></a:p></a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>销量</a:t></a:r></a:p></a:txBody></a:tc></a:tr>
            <a:tr><a:tc><a:txBody><a:p><a:r><a:t>华东</a:t></a:r></a:p></a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>120</a:t></a:r></a:p></a:txBody></a:tc></a:tr>
        </a:tbl></a:graphicData></a:graphic></p:graphicFrame></p:spTree></p:cSld></p:sld>"#;

    #[test]
    fn 照放映的先后一页一节_标题_文字框_表格() {
        let path = pack(
            "a.pptx",
            &[
                ("ppt/presentation.xml", DECK),
                ("ppt/_rels/presentation.xml.rels", RELS),
                ("ppt/slides/slide1.xml", FIRST),
                ("ppt/slides/slide2.xml", SECOND),
            ],
        );
        let preview = crate::convert(&path, 1 << 20).unwrap();
        let _ = std::fs::remove_file(&path);
        // 放映的先后照 presentation.xml（第一页是 slide2.xml）
        assert_eq!(
            preview.text,
            "## 1\n\n| 区域 | 销量 |\n| --- | --- |\n| 华东 | 120 |\n\n\
             ## 2 · 季度总结\n\n- 收入增长\n  - 线上 +12%"
        );
    }
}
