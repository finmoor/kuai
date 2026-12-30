//! 对话页上程序的 mod 画的横条、面板，上下文的明细，和右侧栏的指令、记忆、MCP 服务：各端照着画的样子。
//! 三端共用。
//!
//! 一棵树（[`fr_core::mods::Node`]）拉平成一列（[`ModTree`]）：孩子写的是下标，手机的绑定不认一层套一层的
//! 类型。

use fr_core::about::{About, Memories};
use fr_core::agent_view::tokens_label;
use fr_core::i18n::tr;
use fr_core::mods::{Node, Place, Span, Usage};
use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ModTree {
    pub nodes: Vec<ModNode>,
    /// 最外面的几个，从上到下
    pub roots: Vec<u32>,
}

/// 同 [`Node`]。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModNode {
    Box {
        style: ModStyle,
        kids: Vec<u32>,
    },
    Text {
        spans: Vec<ModSpan>,
        /// 一行放不下就截断
        cut: bool,
    },
    Raster {
        columns: u32,
        rows: Vec<Vec<ModSpan>>,
    },
    Bar {
        label: String,
        note: String,
        /// 百分之几；没有是不知道什么时候完
        fill: Option<u32>,
        color: String,
    },
}

/// 颜色是 `#rrggbb` 或 [`fr_core::mods::tone`] 里的名字，空的是默认。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ModSpan {
    pub text: String,
    pub color: String,
    pub back: String,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

/// 同 [`fr_core::mods::Style`]：左右的是几格，上下的是几行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ModStyle {
    pub column: bool,
    pub wrap: bool,
    pub gap: u32,
    pub width: Option<u32>,
    pub share: Option<u32>,
    pub height: Option<u32>,
    pub grow: u32,
    pub firm: bool,
    pub justify: ModPlace,
    pub align: ModPlace,
    pub pad: ModSides,
    pub margin: ModSides,
    pub border: String,
    pub back: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ModSides {
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
    pub left: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum ModPlace {
    #[default]
    Start,
    Center,
    End,
    Between,
    Around,
}

impl ModTree {
    pub fn of(trees: &[Node]) -> ModTree {
        let mut tree = ModTree::default();
        tree.roots = trees.iter().map(|node| tree.add(node)).collect();
        tree
    }

    /// 终端里的一块画面：一张格子图。
    pub fn screen(shown: &fr_core::agent::Glimpse) -> ModTree {
        let mut rows = shown.rows.clone();
        // 格子图里的字只分颜色
        for span in rows.iter_mut().flatten() {
            if span.dim && span.color.is_empty() {
                span.color = "muted".into();
            }
        }
        ModTree::of(&[Node::Raster {
            columns: shown.columns,
            rows,
        }])
    }

    fn add(&mut self, node: &Node) -> u32 {
        let made = match node {
            Node::Box { style, kids } => {
                let sides = |sides: [u16; 4]| {
                    let [top, right, bottom, left] = sides.map(u32::from);
                    ModSides {
                        top,
                        right,
                        bottom,
                        left,
                    }
                };
                let place = |place: Place| match place {
                    Place::Start => ModPlace::Start,
                    Place::Center => ModPlace::Center,
                    Place::End => ModPlace::End,
                    Place::Between => ModPlace::Between,
                    Place::Around => ModPlace::Around,
                };
                ModNode::Box {
                    style: ModStyle {
                        column: style.column,
                        wrap: style.wrap,
                        gap: style.gap.into(),
                        width: style.width.map(u32::from),
                        share: style.share.map(u32::from),
                        height: style.height.map(u32::from),
                        grow: style.grow.into(),
                        firm: style.firm,
                        justify: place(style.justify),
                        align: place(style.align),
                        pad: sides(style.pad),
                        margin: sides(style.margin),
                        border: style.border.clone(),
                        back: style.back.clone(),
                    },
                    kids: kids.iter().map(|kid| self.add(kid)).collect(),
                }
            }
            Node::Text { spans, cut } => ModNode::Text {
                spans: spans.iter().map(ModSpan::of).collect(),
                cut: *cut,
            },
            Node::Raster { columns, rows } => ModNode::Raster {
                columns: (*columns).into(),
                rows: (rows.iter())
                    .map(|row| row.iter().map(ModSpan::of).collect())
                    .collect(),
            },
            Node::Bar {
                label,
                note,
                fill,
                color,
            } => ModNode::Bar {
                label: label.clone(),
                note: note.clone(),
                fill: fill.map(u32::from),
                color: color.clone(),
            },
        };
        self.nodes.push(made);
        self.nodes.len() as u32 - 1
    }
}

impl ModSpan {
    fn of(span: &Span) -> ModSpan {
        ModSpan {
            text: span.text.clone(),
            color: span.color.clone(),
            back: span.back.clone(),
            bold: span.bold,
            dim: span.dim,
            italic: span.italic,
            underline: span.underline,
            strike: span.strike,
        }
    }
}

/// 格子图里的一个字怎么画成方块：从上往下从几分之几处开始、有多高（千分之几），画满一格宽。不是方块的字是
/// None，照字画。照字画的方块在比例字体里对不齐，行间还有缝。
pub fn block(glyph: char) -> Option<(u32, u32)> {
    Some(match glyph {
        '█' => (0, 1000),
        '▀' => (0, 500),
        '▔' => (0, 125),
        // ▁▂▃▄▅▆▇
        '▁'..='▇' => {
            let high = (glyph as u32 - '▁' as u32 + 1) * 125;
            (1000 - high, high)
        }
        _ => return None,
    })
}

/// 颜色的名字（[`fr_core::mods::tone`]）在深色、浅色下是什么，`#rrggbb` 照原样。`muted`、`border`、`accent`、
/// `panel`、`text`（正文）、`ground`（窗口的底）和认不出的是空的：界面用自己的次要字、边框、主色字、淡底色，认不出的用正文的。
pub fn color(name: &str, dark: bool) -> String {
    let (on_dark, on_light) = match name {
        "red" | "bad" => ("#f0746b", "#c23a2e"),
        "orange" => ("#eb915c", "#c2571f"),
        "yellow" => ("#c9b04e", "#8f7a12"),
        "warn" => ("#e6ad4d", "#a86a00"),
        "green" | "good" => ("#7fbe78", "#2f7d3c"),
        "cyan" => ("#3fb3c0", "#0b8894"),
        "blue" => ("#6f9bf5", "#2f6ae0"),
        "purple" => ("#a78bf0", "#7a54d6"),
        "pink" => ("#e07ab4", "#c8418f"),
        "claude" => ("#d97757", "#c4613f"),
        name if name.starts_with('#') => (name, name),
        _ => return String::new(),
    };
    match dark {
        true => on_dark,
        false => on_light,
    }
    .to_string()
}

/// 右侧栏里一个开着的面板。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PaneTab {
    pub key: String,
    pub title: String,
    /// 变了就重读画面（`chat.pane`）
    pub rev: u64,
}

impl PaneTab {
    pub fn all(panes: &[fr_core::mods::Pane]) -> Vec<PaneTab> {
        (panes.iter())
            .map(|pane| PaneTab {
                key: pane.key.clone(),
                title: pane.title.clone(),
                rev: pane.rev,
            })
            .collect()
    }
}

// ---------- 上下文的明细 ----------

/// 点开上下文百分比看到的。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ContextView {
    /// 用了百分之几
    pub percent: u32,
    pub used: String,
    pub max: String,
    pub rows: Vec<ContextRow>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ContextRow {
    pub id: String,
    pub label: String,
    /// 「31k」
    pub tokens: String,
    /// 占一共的百分之几：写的、画条用的（千分之几）
    pub share: String,
    pub part: u32,
    /// 颜色的名字（见 [`fr_core::mods::tone`]）；空着的地方是 `panel`
    pub color: String,
    /// 用掉的；不是的是压缩预留、可用空间、用到才加载的，写在后面一组
    pub used: bool,
    /// 里面各是什么，点开看
    pub more: Vec<ContextMore>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ContextMore {
    pub name: String,
    pub tokens: String,
}

/// 一项点开以后最多列几个，别的合成一行。
const MORE: usize = 12;

pub fn context(usage: &Usage) -> ContextView {
    /// 照颜色在一起时分得开的先后
    const COLORS: [&str; 8] = [
        "blue", "orange", "green", "yellow", "purple", "cyan", "pink", "muted",
    ];
    let max = usage.max.max(1) as f64;
    let rows = (usage.parts.iter().enumerate()).map(|(at, part)| {
        let used = part.kind == "used" || part.kind.is_empty();
        let share = part.tokens as f64 / max * 100.0;
        let mut more: Vec<ContextMore> = (part.more.iter().take(MORE))
            .map(|one| ContextMore {
                name: one.name.clone(),
                tokens: tokens_label(one.tokens),
            })
            .collect();
        let rest = part.more.get(MORE..).unwrap_or_default();
        if !rest.is_empty() {
            more.push(ContextMore {
                name: fr_core::tf!("其余 {n} 个", n = rest.len()),
                tokens: tokens_label(rest.iter().map(|one| one.tokens).sum()),
            });
        }
        ContextRow {
            id: part.id.clone(),
            label: part.label(),
            tokens: tokens_label(part.tokens),
            share: match share {
                _ if part.kind == "deferred" => "—".to_string(),
                share if share < 0.1 => "<0.1%".to_string(),
                share => format!("{share:.1}%"),
            },
            part: match part.kind.as_str() {
                "deferred" => 0,
                _ => (share * 10.0).round() as u32,
            },
            color: match part.kind.as_str() {
                "buffer" => "border",
                "free" | "deferred" => "panel",
                _ => COLORS[at.min(COLORS.len() - 1)],
            }
            .to_string(),
            used,
            more,
        }
    });
    ContextView {
        percent: (usage.used as f64 / max * 100.0).round() as u32,
        used: tokens_label(usage.used),
        max: tokens_label(usage.max),
        rows: rows.collect(),
    }
}

// ---------- 指令、记忆、MCP 服务 ----------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AboutView {
    pub rules: Vec<RuleRow>,
    /// 有几条记忆；没有记忆这回事是 None
    pub memories: Option<u32>,
    pub servers: Vec<ServerRow>,
    /// MCP 服务的清单改过，这个会话还是旧的那份：写「更改在重启会话后生效」，给「重启会话」（休眠再接上）
    pub late: bool,
}

/// 指令弹窗里的一个标签。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RuleRow {
    pub scope: String,
    pub label: String,
    pub note: String,
    /// 目录和文件名：读写照 `fs.*` 的 `repo`、`path`
    pub dir: String,
    pub name: String,
    pub exists: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ServerRow {
    pub name: String,
    /// 图标画它的头一个字
    pub mark: String,
    /// 「26 个工具」「未连接」；没带上的是原因；不知道是空的
    pub state: String,
    /// 没带上：`state` 用警告色
    pub warn: bool,
    /// 写在哪个文件里、由谁提供
    pub from: String,
    pub connected: bool,
    /// 能重新连接
    pub again: bool,
}

pub fn about(about: &About) -> AboutView {
    AboutView {
        rules: (about.rules.iter())
            .map(|rule| RuleRow {
                scope: rule.scope.clone(),
                label: rule.label(),
                note: rule.note().to_string(),
                dir: rule.dir.clone(),
                name: rule.name.clone(),
                exists: rule.exists,
            })
            .collect(),
        memories: (about.memory.as_ref()).map(|memory| memory.count as u32),
        servers: (about.servers.iter())
            .map(|server| ServerRow {
                name: server.name.clone(),
                mark: (server.name.rsplit(' ').next().unwrap_or_default().chars())
                    .find(|c| c.is_alphanumeric())
                    .map_or("M".into(), |c| c.to_uppercase().collect()),
                state: server.state(),
                warn: !server.off && !server.why.is_empty(),
                from: match (server.kuai, server.from.as_str()) {
                    (true, _) => tr("由 Kuai 提供").to_string(),
                    (false, "") => tr("插件或账号提供").to_string(),
                    (false, file) => file.to_string(),
                },
                connected: server.tools.is_some_and(|tools| tools > 0),
                again: about.reconnect && !server.off && server.why.is_empty(),
            })
            .collect(),
        late: about.servers.iter().any(|server| server.late),
    }
}

/// 记忆弹窗：左边一列。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemoryPage {
    /// 读写照 `fs.*` 的 `repo`
    pub dir: String,
    pub rows: Vec<MemoryRow>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemoryRow {
    pub file: String,
    pub name: String,
    pub about: String,
    pub kind: String,
    /// 1970 年以来的秒数
    pub updated: u64,
    /// 索引：能改不能删
    pub index: bool,
}

pub fn memories(list: &Memories) -> MemoryPage {
    MemoryPage {
        dir: list.dir.clone(),
        rows: (list.items.iter())
            .map(|one| MemoryRow {
                file: one.file.clone(),
                name: one.name.clone(),
                about: one.about.clone(),
                kind: one.kind_label().to_string(),
                updated: one.updated / 1000,
                index: one.index,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use fr_core::mods::{Detail, Part, Style};

    use super::*;

    #[test]
    fn mcp_服务写出是谁提供的_没带上的写原因() {
        use fr_core::about::Server;
        let told = About {
            reconnect: true,
            servers: vec![
                Server {
                    name: "linear".into(),
                    kuai: true,
                    tools: Some(12),
                    ..Server::default()
                },
                Server {
                    name: "GitHub".into(),
                    kuai: true,
                    why: "缺少密钥 GITHUB_TOKEN".into(),
                    ..Server::default()
                },
                Server {
                    name: "demo".into(),
                    from: ".mcp.json".into(),
                    ..Server::default()
                },
                Server {
                    name: "claude.ai Docs".into(),
                    ..Server::default()
                },
            ],
            ..About::default()
        };
        let view = about(&told);
        let said: Vec<(&str, &str, bool, bool)> = (view.servers.iter())
            .map(|one| (&*one.from, &*one.state, one.warn, one.again))
            .collect();
        assert_eq!(
            said,
            [
                ("由 Kuai 提供", "12 个工具", false, true),
                ("由 Kuai 提供", "缺少密钥 GITHUB_TOKEN", true, false),
                (".mcp.json", "", false, true),
                ("插件或账号提供", "", false, true),
            ]
        );
        assert!(!view.late);
        let mut changed = told;
        changed.servers[0].late = true;
        assert!(about(&changed).late);
    }

    #[test]
    fn 拉平以后孩子对得上() {
        let text = |text: &str| Node::Text {
            spans: vec![Span {
                text: text.into(),
                ..Span::default()
            }],
            cut: false,
        };
        let tree = ModTree::of(&[
            Node::Box {
                style: Style {
                    pad: [1, 2, 3, 4],
                    ..Style::default()
                },
                kids: vec![
                    text("甲"),
                    Node::Box {
                        style: Style::default(),
                        kids: vec![text("乙")],
                    },
                ],
            },
            text("丙"),
        ]);
        let said = |at: u32| match &tree.nodes[at as usize] {
            ModNode::Text { spans, .. } => spans[0].text.clone(),
            other => panic!("{other:?}"),
        };
        let kids = |at: u32| match &tree.nodes[at as usize] {
            ModNode::Box { kids, .. } => kids.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(said(tree.roots[1]), "丙");
        let top = kids(tree.roots[0]);
        assert_eq!(
            (said(top[0]), said(kids(top[1])[0])),
            ("甲".into(), "乙".into())
        );
        let ModNode::Box { style, .. } = &tree.nodes[tree.roots[0] as usize] else {
            panic!()
        };
        assert_eq!((style.pad.top, style.pad.left), (1, 4));
    }

    #[test]
    fn 颜色的名字都认得() {
        for name in [
            "red", "orange", "yellow", "green", "cyan", "blue", "purple", "pink", "claude",
        ] {
            assert!(color(name, true).starts_with('#') && color(name, true) != color(name, false));
        }
        assert_eq!(color("#123456", false), "#123456");
        assert_eq!(color("muted", true), "");
    }

    #[test]
    fn 方块字() {
        assert_eq!(block('█'), Some((0, 1000)));
        assert_eq!(block('▄'), Some((500, 500)));
        assert_eq!(block('▁'), Some((875, 125)));
        assert_eq!(block('▔'), Some((0, 125)));
        assert_eq!(block('a'), None);
    }

    #[test]
    fn 上下文明细的几行() {
        let part = |id: &str, tokens: u64, kind: &str, more: usize| Part {
            id: id.into(),
            name: id.into(),
            tokens,
            kind: kind.into(),
            more: (0..more)
                .map(|n| Detail {
                    name: format!("f{n}"),
                    tokens: 1000,
                })
                .collect(),
        };
        let view = context(&Usage {
            used: 34_000,
            max: 200_000,
            parts: vec![
                part("memory_files", 31_000, "used", 15),
                part("messages", 100, "used", 0),
                part("free_space", 166_000, "free", 0),
            ],
        });
        assert_eq!((view.percent, view.max.as_str()), (17, "200k"));
        assert_eq!(
            (view.rows[0].share.as_str(), view.rows[0].part),
            ("15.5%", 155)
        );
        assert_eq!(view.rows[0].more.len(), 13);
        assert_eq!(view.rows[0].more[12].name, "其余 3 个");
        assert_eq!(view.rows[1].share, "<0.1%");
        assert_eq!(
            (view.rows[2].used, view.rows[2].color.as_str()),
            (false, "panel")
        );
    }
}
