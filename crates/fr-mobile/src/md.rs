//! 对话里的 Markdown 拆成界面好画的块和样式段（[`MdBlock`]、[`MdSpan`]），解析用的和电脑版同一个库
//! （`markdown`，GFM）。

use markdown::mdast::{AlignKind, Node};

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
    /// 表格：格子在 `rows`（第一行是表头，各行格数相同），各列的对齐在 `aligns`
    Table,
    /// 单独成段的图片：地址在 `code`，说明文字在 `spans`
    Image,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MdAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MdBlock {
    pub kind: MdKind,
    /// 标题的级别（1～6）、列表的层数
    pub level: u8,
    pub marker: String,
    pub spans: Vec<MdSpan>,
    pub code: String,
    /// 表格的行，每行是各格的样式段；别的块是空的
    pub rows: Vec<Vec<Vec<MdSpan>>>,
    pub aligns: Vec<MdAlign>,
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
            rows: Vec::new(),
            aligns: Vec::new(),
        }
    }
}

/// 对话里的 Markdown 原文（回答、计划、步骤里的说明）排成块：对话行给的是原文（和网页端共用），界面
/// 显示时调，按原文记着结果。
#[uniffi::export]
pub fn parse_markdown(text: String) -> Vec<MdBlock> {
    parse(&text)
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

/// 开头的 front matter（连着上下两行 `---`）：排成代码块。
pub(crate) fn front(text: &str) -> MdBlock {
    let text = text.trim_start_matches('\u{feff}').trim_end();
    let mut lines: Vec<&str> = text.lines().skip(1).collect();
    lines.pop();
    MdBlock {
        code: lines.join("\n"),
        marker: match text.starts_with('+') {
            true => "toml".to_string(),
            false => "yaml".to_string(),
        },
        ..MdBlock::new(MdKind::Code, Vec::new())
    }
}

/// 块一级的节点。`depth` 是列表的层数。
fn blocks(node: &Node, depth: u8, out: &mut Vec<MdBlock>) {
    match node {
        Node::Root(root) => root
            .children
            .iter()
            .for_each(|child| blocks(child, depth, out)),
        Node::Paragraph(p) => match images_only(&p.children) {
            Some(images) => out.extend(images),
            None => out.push(MdBlock::new(MdKind::Paragraph, spans_of(&p.children))),
        },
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
            // 格数以分隔行为准：少的补空格子，多的不要
            let cols = table.align.len();
            let rows = table
                .children
                .iter()
                .filter_map(|row| match row {
                    Node::TableRow(row) => Some(
                        (0..cols)
                            .map(|index| {
                                row.children
                                    .get(index)
                                    .and_then(Node::children)
                                    .map(|children| spans_of(children))
                                    .unwrap_or_default()
                            })
                            .collect(),
                    ),
                    _ => None,
                })
                .collect();
            let aligns = table
                .align
                .iter()
                .map(|align| match align {
                    AlignKind::Center => MdAlign::Center,
                    AlignKind::Right => MdAlign::Right,
                    AlignKind::Left | AlignKind::None => MdAlign::Left,
                })
                .collect();
            out.push(MdBlock {
                rows,
                aligns,
                ..MdBlock::new(MdKind::Table, Vec::new())
            });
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

/// 段落里只有图片（中间可以有空白、换行）：一张一块。
fn images_only(children: &[Node]) -> Option<Vec<MdBlock>> {
    let mut out = Vec::new();
    for child in children {
        match child {
            Node::Image(image) => out.push(MdBlock {
                code: image.url.clone(),
                ..MdBlock::new(
                    MdKind::Image,
                    vec![MdSpan {
                        text: image.alt.clone(),
                        ..MdSpan::default()
                    }],
                )
            }),
            Node::Text(text) if text.value.trim().is_empty() => {}
            Node::Break(_) => {}
            _ => return None,
        }
    }
    (!out.is_empty()).then_some(out)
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
        // 表格里常用 <br> 换行
        Node::Html(html) if is_br(&html.value) => push("\n", style),
        Node::Html(html) => push(&html.value, style),
        // 夹在文字里的图片：写说明文字（没有就写地址），点了打开
        Node::Image(image) => push(
            match image.alt.is_empty() {
                true => &image.url,
                false => &image.alt,
            },
            &MdSpan {
                // 包在链接里的（徽章）照链接走
                link: match style.link.is_empty() {
                    true => image.url.clone(),
                    false => style.link.clone(),
                },
                ..style.clone()
            },
        ),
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

fn is_br(html: &str) -> bool {
    let tag = html.trim().to_ascii_lowercase();
    matches!(tag.as_str(), "<br>" | "<br/>" | "<br />")
}

#[cfg(test)]
mod tests {
    use super::{MdAlign, MdKind, MdSpan, parse};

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
    fn 图片() {
        let blocks = parse(
            "![截图](shots/a.png)\n![](b.png)\n\n看 ![图](c.png) 和 [![徽章](d.svg)](https://e.com)\n",
        );
        assert_eq!(
            blocks
                .iter()
                .map(|b| (b.kind.clone(), b.code.as_str()))
                .collect::<Vec<_>>(),
            [
                (MdKind::Image, "shots/a.png"),
                (MdKind::Image, "b.png"),
                (MdKind::Paragraph, "")
            ]
        );
        assert_eq!(blocks[0].spans[0].text, "截图");
        let links: Vec<(&str, &str)> = blocks[2]
            .spans
            .iter()
            .filter(|s| !s.link.is_empty())
            .map(|s| (s.text.as_str(), s.link.as_str()))
            .collect();
        assert_eq!(links, [("图", "c.png"), ("徽章", "https://e.com")]);
    }

    #[test]
    fn 链接和表格() {
        let blocks = parse(
            "看 [文档](https://example.com)\n\n| a | 数 |\n|---|--:|\n| **1** | 2<br>3 |\n| 只有一格 |\n",
        );
        assert!(
            blocks[0]
                .spans
                .iter()
                .any(|s| s.link == "https://example.com" && s.text == "文档")
        );
        let table = &blocks[1];
        assert_eq!(table.kind, MdKind::Table);
        assert_eq!(table.aligns, [MdAlign::Left, MdAlign::Right]);
        let text = |cell: &Vec<MdSpan>| cell.iter().map(|s| s.text.as_str()).collect::<String>();
        let grid: Vec<Vec<String>> = table
            .rows
            .iter()
            .map(|row| row.iter().map(text).collect())
            .collect();
        assert_eq!(
            grid,
            [["a", "数"], ["1", "2\n3"], ["只有一格", ""]]
                .map(|row| row.map(String::from).to_vec())
        );
        assert!(table.rows[1][0][0].bold);
    }
}
