//! 对话里的 Markdown 拆成界面好画的块和样式段（[`MdBlock`]、[`MdSpan`]），解析用的和电脑版同一个库
//! （`markdown`，GFM）。表格一行写成一段，格子之间用竖线隔开。

use markdown::mdast::Node;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MdKind {
    Paragraph,
    Heading,
    /// 列表的一项：`marker` 是「•」「1.」「☐」这样，`level` 是第几层（从 0 起）
    Item,
    Quote,
    /// 代码块：字在 `code`，`marker` 是语言
    Code,
    Rule,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MdBlock {
    pub kind: MdKind,
    /// 标题的级别（1～6）、列表的层数
    pub level: u8,
    pub marker: String,
    pub spans: Vec<MdSpan>,
    pub code: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct MdSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    /// 链接的地址；不是链接是空的
    pub link: String,
}

impl MdBlock {
    fn new(kind: MdKind, spans: Vec<MdSpan>) -> MdBlock {
        MdBlock {
            kind,
            level: 0,
            marker: String::new(),
            spans,
            code: String::new(),
        }
    }
}

/// 解析一段 Markdown。解析不了的（几乎不会）整段当普通文字。
pub fn parse(text: &str) -> Vec<MdBlock> {
    let options = markdown::ParseOptions::gfm();
    match markdown::to_mdast(text, &options) {
        Ok(root) => {
            let mut out = Vec::new();
            blocks(&root, 0, &mut out);
            out
        }
        Err(_) => vec![MdBlock::new(
            MdKind::Paragraph,
            vec![MdSpan {
                text: text.to_string(),
                ..MdSpan::default()
            }],
        )],
    }
}

/// 块一级的节点。`depth` 是列表的层数。
fn blocks(node: &Node, depth: u8, out: &mut Vec<MdBlock>) {
    match node {
        Node::Root(root) => root
            .children
            .iter()
            .for_each(|child| blocks(child, depth, out)),
        Node::Paragraph(p) => out.push(MdBlock::new(MdKind::Paragraph, spans_of(&p.children))),
        Node::Heading(h) => out.push(MdBlock {
            level: h.depth,
            ..MdBlock::new(MdKind::Heading, spans_of(&h.children))
        }),
        Node::Code(code) => out.push(MdBlock {
            code: code.value.clone(),
            marker: code.lang.clone().unwrap_or_default(),
            ..MdBlock::new(MdKind::Code, Vec::new())
        }),
        Node::Math(math) => out.push(MdBlock {
            code: math.value.clone(),
            ..MdBlock::new(MdKind::Code, Vec::new())
        }),
        Node::ThematicBreak(_) => out.push(MdBlock::new(MdKind::Rule, Vec::new())),
        Node::Blockquote(quote) => {
            let mut inner = Vec::new();
            quote
                .children
                .iter()
                .for_each(|child| blocks(child, depth, &mut inner));
            for mut block in inner {
                if block.kind == MdKind::Paragraph {
                    block.kind = MdKind::Quote;
                }
                out.push(block);
            }
        }
        Node::List(list) => {
            for (index, item) in list.children.iter().enumerate() {
                let Node::ListItem(item) = item else {
                    continue;
                };
                let marker = match (item.checked, list.ordered) {
                    (Some(true), _) => "☑".to_string(),
                    (Some(false), _) => "☐".to_string(),
                    (None, true) => format!("{}.", list.start.unwrap_or(1) + index as u32),
                    (None, false) => "•".to_string(),
                };
                let mut first = true;
                for child in &item.children {
                    match child {
                        // 项里的第一段写在记号后面；后面的段落接着缩进
                        Node::Paragraph(p) => {
                            out.push(MdBlock {
                                level: depth,
                                marker: match first {
                                    true => marker.clone(),
                                    false => String::new(),
                                },
                                ..MdBlock::new(MdKind::Item, spans_of(&p.children))
                            });
                            first = false;
                        }
                        Node::List(_) => blocks(child, depth.saturating_add(1), out),
                        other => blocks(other, depth, out),
                    }
                }
                if first {
                    out.push(MdBlock {
                        level: depth,
                        marker,
                        ..MdBlock::new(MdKind::Item, Vec::new())
                    });
                }
            }
        }
        Node::Table(table) => {
            for row in &table.children {
                let Node::TableRow(row) = row else {
                    continue;
                };
                let mut spans = Vec::new();
                for (index, cell) in row.children.iter().enumerate() {
                    if index > 0 {
                        spans.push(MdSpan {
                            text: " │ ".into(),
                            ..MdSpan::default()
                        });
                    }
                    if let Some(children) = cell.children() {
                        spans.extend(spans_of(children));
                    }
                }
                out.push(MdBlock::new(MdKind::Paragraph, spans));
            }
        }
        Node::Html(html) => out.push(MdBlock::new(
            MdKind::Paragraph,
            vec![MdSpan {
                text: html.value.clone(),
                ..MdSpan::default()
            }],
        )),
        other => {
            if let Some(children) = other.children() {
                children.iter().for_each(|child| blocks(child, depth, out));
            }
        }
    }
}

/// 行内的节点拼成样式段（相邻的同样式合成一段）。
fn spans_of(children: &[Node]) -> Vec<MdSpan> {
    let mut out: Vec<MdSpan> = Vec::new();
    for child in children {
        inline(child, &MdSpan::default(), &mut out);
    }
    out
}

fn inline(node: &Node, style: &MdSpan, out: &mut Vec<MdSpan>) {
    let mut push = |text: &str, style: &MdSpan| {
        if text.is_empty() {
            return;
        }
        match out.last_mut() {
            Some(last)
                if (last.bold, last.italic, last.code, last.strike, &last.link)
                    == (
                        style.bold,
                        style.italic,
                        style.code,
                        style.strike,
                        &style.link,
                    ) =>
            {
                last.text.push_str(text)
            }
            _ => out.push(MdSpan {
                text: text.to_string(),
                ..style.clone()
            }),
        }
    };
    let nested = |style: MdSpan, children: &[Node], out: &mut Vec<MdSpan>| {
        for child in children {
            inline(child, &style, out);
        }
    };
    match node {
        Node::Text(text) => push(&text.value, style),
        Node::InlineCode(code) => push(
            &code.value,
            &MdSpan {
                code: true,
                ..style.clone()
            },
        ),
        Node::InlineMath(math) => push(
            &math.value,
            &MdSpan {
                code: true,
                ..style.clone()
            },
        ),
        Node::Break(_) => push("\n", style),
        Node::Html(html) => push(&html.value, style),
        Node::Image(image) => push(&image.alt, style),
        Node::Strong(strong) => nested(
            MdSpan {
                bold: true,
                ..style.clone()
            },
            &strong.children,
            out,
        ),
        Node::Emphasis(em) => nested(
            MdSpan {
                italic: true,
                ..style.clone()
            },
            &em.children,
            out,
        ),
        Node::Delete(del) => nested(
            MdSpan {
                strike: true,
                ..style.clone()
            },
            &del.children,
            out,
        ),
        Node::Link(link) => nested(
            MdSpan {
                link: link.url.clone(),
                ..style.clone()
            },
            &link.children,
            out,
        ),
        other => {
            if let Some(children) = other.children() {
                nested(style.clone(), children, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MdKind, parse};

    #[test]
    fn 段落列表代码() {
        let blocks = parse(
            "已改为**按宽度**分列：\n\n- 640px 以下一列\n- 间距 `24px`\n  1. 里面\n\n```rust\nfn a() {}\n```\n",
        );
        let kinds: Vec<MdKind> = blocks.iter().map(|b| b.kind.clone()).collect();
        assert_eq!(
            kinds,
            [
                MdKind::Paragraph,
                MdKind::Item,
                MdKind::Item,
                MdKind::Item,
                MdKind::Code
            ]
        );
        assert!(blocks[0].spans.iter().any(|s| s.bold && s.text == "按宽度"));
        assert_eq!(blocks[1].marker, "•");
        assert!(blocks[2].spans.iter().any(|s| s.code && s.text == "24px"));
        assert_eq!((blocks[3].level, blocks[3].marker.as_str()), (1, "1."));
        assert_eq!(
            (blocks[4].marker.as_str(), blocks[4].code.as_str()),
            ("rust", "fn a() {}")
        );
    }

    #[test]
    fn 链接和表格() {
        let blocks = parse("看 [文档](https://example.com)\n\n| a | b |\n|---|---|\n| 1 | 2 |\n");
        assert!(
            blocks[0]
                .spans
                .iter()
                .any(|s| s.link == "https://example.com" && s.text == "文档")
        );
        let row: String = blocks[2].spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(row, "1 │ 2");
    }
}
