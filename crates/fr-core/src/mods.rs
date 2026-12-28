//! Claude Code 的 mod 在它界面里画的东西：输入框上方的横条、停在旁边的面板；和上下文的明细。
//!
//! 来路：kuaid 给它带上自己的小 mod（`kuaid` 的 `claude_mod/`），把别的 mod 画的树原样写成文件，这里
//! 读成各端都好画的样子（[`Node`]）：尺寸一律是字符格，颜色只剩 `#rrggbb` 和一小批名字（[`tone`]），
//! 一格一格的图（`Raster`）解成一行行的字。能点、能填的（按钮、输入框）只留它上面的字：对话页里先只能看。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 一次读上下文的明细（回 [`Usage`]）。
pub const CONTEXT: &str = "chat.context";
/// 一个面板现在的画面（[`PaneAsk`] → [`PaneView`]）。
pub const PANE: &str = "chat.pane";
/// 关掉一个面板（[`PaneAsk`]）。
pub const PANE_CLOSE: &str = "chat.pane.close";

/// 一棵树最多这么多节点、这么深：多的不要
const NODES: usize = 6000;
const DEPTH: usize = 60;

/// 一个开着的面板。画面大，要看时再读（`chat.pane`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pane {
    /// `哪个 mod/面板的编号`
    pub key: String,
    pub title: String,
    /// 画面变了就换一个
    pub rev: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneAsk {
    pub id: String,
    pub key: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneView {
    pub rev: u64,
    pub tree: Vec<Node>,
}

/// 画面里的一块。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Node {
    /// 装别的，横着排或竖着排
    Box {
        #[serde(flatten)]
        style: Style,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        kids: Vec<Node>,
    },
    /// 一段字：几截各有各的样子。`cut`：一行放不下就截断，不折行
    Text {
        spans: Vec<Span>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        cut: bool,
    },
    /// 一格一格画的图（柱状图、色条）：每行从左到右几截
    Raster { columns: u16, rows: Vec<Vec<Span>> },
    /// 进度条：`fill` 是百分之几，没有是不知道什么时候完
    Bar {
        label: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        note: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<u8>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        color: String,
    },
}

/// 样子一致的一截字。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub text: String,
    /// 空着是正文的颜色，见 [`tone`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub back: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dim: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub underline: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strike: bool,
}

/// 一块怎么排。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Style {
    /// 竖着排
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub column: bool,
    /// 放不下时换行
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wrap: bool,
    /// 各块之间空几格（竖着排的是几行）
    #[serde(default, skip_serializing_if = "zero")]
    pub gap: u16,
    /// 宽几格；`share`：占上一层的百分之几
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<u16>,
    /// 高几行
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u16>,
    /// 有空着的地方时占几份
    #[serde(default, skip_serializing_if = "zero")]
    pub grow: u16,
    /// 放不下时不许变窄
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub firm: bool,
    #[serde(default, skip_serializing_if = "Place::is_start")]
    pub justify: Place,
    #[serde(default, skip_serializing_if = "Place::is_start")]
    pub align: Place,
    /// 里面、外面空的：上、右、下、左，上下是几行，左右是几格
    #[serde(default, skip_serializing_if = "blank")]
    pub pad: [u16; 4],
    #[serde(default, skip_serializing_if = "blank")]
    pub margin: [u16; 4],
    /// 有边框时是它的颜色（没说颜色的是 `border`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub border: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub back: String,
}

fn zero(number: &u16) -> bool {
    *number == 0
}

fn blank(sides: &[u16; 4]) -> bool {
    *sides == [0; 4]
}

/// 靠哪边。横着排时 `align` 说的是上下。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// `align` 没说的也是它：撑满
    #[default]
    Start,
    Center,
    End,
    /// 两头对齐
    Between,
    Around,
}

impl Place {
    fn is_start(&self) -> bool {
        *self == Place::Start
    }

    fn read(value: &Value) -> Place {
        match value.as_str().unwrap_or_default() {
            "center" => Place::Center,
            "flex-end" => Place::End,
            "space-between" => Place::Between,
            "space-around" | "space-evenly" => Place::Around,
            _ => Place::Start,
        }
    }
}

/// 颜色的名字归成的几种，各端照自己的配色画：`muted`、`border`、`accent`、`good`、`warn`、`bad`、`claude`、
/// `panel`（淡的底色），和 `red`、`orange`、`yellow`、`green`、`cyan`、`blue`、`purple`、`pink`。
/// 认不出的、说是正文颜色的是空的；`#rrggbb` 照原样。
pub fn tone(name: &str) -> String {
    let name = name.trim();
    if let Some(hex) = name.strip_prefix('#') {
        let hex = hex.to_ascii_lowercase();
        return match hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            true if hex.len() == 6 || hex.len() == 8 => format!("#{}", &hex[..6]),
            true if hex.len() == 3 => {
                let twice: String = hex.chars().flat_map(|c| [c, c]).collect();
                format!("#{twice}")
            }
            _ => String::new(),
        };
    }
    if let Some(inside) = (name.strip_prefix("rgb(")).and_then(|rest| rest.strip_suffix(')')) {
        let parts: Vec<u8> = inside
            .split(',')
            .filter_map(|part| part.trim().parse().ok())
            .collect();
        return match parts[..] {
            [r, g, b] => format!("#{r:02x}{g:02x}{b:02x}"),
            _ => String::new(),
        };
    }
    let name = name.strip_prefix("ansi:").unwrap_or(name);
    let name = name.strip_suffix("_FOR_SUBAGENTS_ONLY").unwrap_or(name);
    let name = name.strip_suffix("Bright").unwrap_or(name);
    match name {
        "inactive" | "subtle" | "gray" | "grey" | "blackBright" => "muted",
        "promptBorder" | "bashBorder" => "border",
        "suggestion" | "permission" | "remember" | "autoAccept" | "merged" => "accent",
        "success" | "diffAdded" | "diffAddedWord" => "good",
        "warning" => "warn",
        "error" | "diffRemoved" | "diffRemovedWord" => "bad",
        "claude" => "claude",
        "userMessageBackground" | "diffAddedDimmed" | "diffRemovedDimmed" => "panel",
        "planMode" => "cyan",
        "ide" => "blue",
        "magenta" => "purple",
        "red" | "orange" | "yellow" | "green" | "cyan" | "blue" | "purple" | "pink" => name,
        _ => "",
    }
    .to_string()
}

/// 画一棵树：小 mod 写下来的一份（`{ type, props, children }`，字直接是字符串）。什么也画不出的是 None。
pub fn read(tree: &Value) -> Option<Node> {
    let mut left = NODES;
    node(tree, DEPTH, &mut left)
}

/// 几棵树，画不出的去掉。
pub fn read_all(trees: &Value) -> Vec<Node> {
    (trees.as_array().into_iter().flatten())
        .filter_map(read)
        .collect()
}

fn node(tree: &Value, deep: usize, left: &mut usize) -> Option<Node> {
    if deep == 0 || *left == 0 {
        return None;
    }
    *left -= 1;
    if let Some(text) = plain(tree) {
        let span = Span {
            text,
            ..Span::default()
        };
        return (!span.text.is_empty()).then(|| Node::Text {
            spans: vec![span],
            cut: false,
        });
    }
    let props = &tree["props"];
    let said = |key: &str| props[key].as_str().unwrap_or_default().to_string();
    let alone = |text: String, color: &str| {
        (!text.trim().is_empty()).then(|| Node::Text {
            spans: vec![Span {
                text,
                color: color.to_string(),
                ..Span::default()
            }],
            cut: false,
        })
    };
    match tree["type"].as_str().unwrap_or_default() {
        "Box" if props["display"] == "none" || props["position"] == "absolute" => None,
        "Box" => Some(Node::Box {
            style: style(props),
            kids: kids(tree)
                .filter_map(|kid| node(kid, deep - 1, left))
                .collect(),
        }),
        "Text" => {
            let mut spans = Vec::new();
            texts(tree, &Span::default(), deep, left, &mut spans);
            (!spans.is_empty()).then(|| Node::Text {
                spans,
                cut: said("wrap").starts_with("truncate"),
            })
        }
        "Raster" => raster(props),
        "Progress" => {
            let max = props["max"].as_f64().unwrap_or(1.0);
            let fill = (props["value"].as_f64())
                .filter(|_| max > 0.0)
                .map(|value| (value / max * 100.0).clamp(0.0, 100.0).round() as u8);
            Some(Node::Bar {
                label: said("label"),
                note: said("valueText"),
                fill,
                color: tone(&said("color")),
            })
        }
        "Button" => alone(said("label"), "accent"),
        "Image" => alone(said("alt"), "muted"),
        "Markdown" => alone(
            match said("text") {
                text if text.is_empty() => said("source"),
                text => text,
            },
            "",
        ),
        // 不认识的：里面有东西就画里面的，没有的写它的名字
        _ => {
            let inside: Vec<Node> = kids(tree)
                .filter_map(|kid| node(kid, deep - 1, left))
                .collect();
            match inside.is_empty() {
                false => Some(Node::Box {
                    style: Style::default(),
                    kids: inside,
                }),
                true => alone(said("label"), ""),
            }
        }
    }
}

/// 直接是字的一个孩子。
fn plain(tree: &Value) -> Option<String> {
    match tree {
        Value::String(text) => Some(clean(text)),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// 去掉控制字符（有的 mod 自己写颜色码）；换行留着。
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            // `ESC [ … 字母`
            '\x1b' => {
                if chars.next() == Some('[') {
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
            }
            '\t' => out.push(' '),
            c if c.is_control() && c != '\n' => {}
            c => out.push(c),
        }
    }
    out
}

fn kids(tree: &Value) -> impl Iterator<Item = &Value> {
    let kids = match &tree["children"] {
        Value::Null => &tree["props"]["children"],
        kids => kids,
    };
    let (many, one) = match kids {
        Value::Array(kids) => (kids.as_slice(), None),
        Value::Null | Value::Bool(_) => (&[][..], None),
        one => (&[][..], Some(one)),
    };
    many.iter().chain(one)
}

/// 一段字里的几截：套在里面的照外面的样子，自己说了的照自己的。
fn texts(tree: &Value, outer: &Span, deep: usize, left: &mut usize, out: &mut Vec<Span>) {
    if deep == 0 {
        return;
    }
    let props = &tree["props"];
    let on = |key: &str, was: bool| props[key].as_bool().unwrap_or(was);
    let mut own = Span {
        text: String::new(),
        color: match props["color"].as_str() {
            Some(name) => tone(name),
            None => outer.color.clone(),
        },
        back: match props["backgroundColor"].as_str() {
            Some(name) => tone(name),
            None => outer.back.clone(),
        },
        bold: on("bold", outer.bold),
        dim: on("dimColor", outer.dim),
        italic: on("italic", outer.italic),
        underline: on("underline", outer.underline),
        strike: on("strikethrough", outer.strike),
    };
    if props["inverse"] == true {
        own.back = match own.color.is_empty() {
            true => "border".to_string(),
            false => std::mem::take(&mut own.color),
        };
    }
    for kid in kids(tree) {
        if *left == 0 {
            return;
        }
        *left -= 1;
        match plain(kid) {
            Some(text) if text.is_empty() => {}
            Some(text) => push(
                out,
                Span {
                    text,
                    ..own.clone()
                },
            ),
            None if kid["type"] == "Text" => texts(kid, &own, deep - 1, left, out),
            None => {
                // 字里面套的链接、按钮：写它的字
                if let Some(label) = kid["props"]["label"].as_str() {
                    let text = clean(label);
                    push(
                        out,
                        Span {
                            text,
                            ..own.clone()
                        },
                    );
                } else {
                    texts(kid, &own, deep - 1, left, out);
                }
            }
        }
    }
}

/// 接在后面：样子和上一截一样的并成一截。
fn push(out: &mut Vec<Span>, span: Span) {
    if let Some(last) = out.last_mut()
        && (Span {
            text: String::new(),
            ..last.clone()
        }) == (Span {
            text: String::new(),
            ..span.clone()
        })
    {
        last.text.push_str(&span.text);
        return;
    }
    out.push(span);
}

/// 几格：数字照数，档位照终端里的（`across`：左右的，不是上下的）。
fn space(value: &Value, across: bool) -> Option<u16> {
    match value {
        Value::Number(number) => number.as_f64().map(cells),
        Value::String(name) => Some(match (name.as_str(), across) {
            ("xs" | "sm", true) | ("md" | "lg", false) => 1,
            ("md", true) | ("xl", false) => 2,
            ("lg", true) => 3,
            ("xl", true) => 4,
            _ => 0,
        }),
        _ => None,
    }
}

fn cells(number: f64) -> u16 {
    number.clamp(0.0, 1000.0).round() as u16
}

fn style(props: &Value) -> Style {
    let said = |key: &str| props[key].as_str().unwrap_or_default();
    let column = said("flexDirection").starts_with("column");
    let sides = |name: &str| {
        let at = |side: &str, axis: &str, across: bool| {
            (space(&props[format!("{name}{side}")], across))
                .or_else(|| space(&props[format!("{name}{axis}")], across))
                .or_else(|| space(&props[name], across))
                .unwrap_or_default()
        };
        [
            at("Top", "Y", false),
            at("Right", "X", true),
            at("Bottom", "Y", false),
            at("Left", "X", true),
        ]
    };
    let size = |key: &str| props[key].as_f64().map(cells);
    let share = (said("width").strip_suffix('%'))
        .and_then(|share| share.trim().parse::<f64>().ok())
        .map(|share| share.clamp(0.0, 100.0).round() as u16);
    Style {
        column,
        wrap: said("flexWrap").starts_with("wrap"),
        gap: (space(
            &props[["columnGap", "rowGap"][usize::from(column)]],
            !column,
        ))
        .or_else(|| space(&props["gap"], !column))
        .unwrap_or_default(),
        width: size("width"),
        share,
        height: size("height"),
        grow: size("flexGrow").unwrap_or_default(),
        firm: props["flexShrink"] == 0,
        justify: Place::read(&props["justifyContent"]),
        align: Place::read(&props["alignItems"]),
        pad: sides("padding"),
        margin: sides("margin"),
        border: match (said("borderStyle"), tone(said("borderColor"))) {
            ("", _) => String::new(),
            (_, color) if color.is_empty() => "border".to_string(),
            (_, color) => color,
        },
        back: tone(said("backgroundColor")),
    }
}

/// 一格一格的图：每格三个小端的 32 位数（字、字的颜色、底色），base64。
fn raster(props: &Value) -> Option<Node> {
    /// 说的是默认的颜色
    const PLAIN: u32 = 0x0100_0000;
    let columns = props["columns"]
        .as_u64()
        .filter(|n| (1..=1000).contains(n))? as usize;
    let rows = props["rows"].as_u64().filter(|n| (1..=500).contains(n))? as usize;
    let bytes = crate::b64::decode(props["cells"].as_str()?)?;
    let words: Vec<u32> = (bytes.as_chunks::<4>().0.iter())
        .map(|word| u32::from_le_bytes(*word))
        .collect();
    if words.len() < columns * rows * 3 {
        return None;
    }
    let color = |word: u32| match word & PLAIN {
        0 => format!("#{:06x}", word & 0xff_ffff),
        _ => String::new(),
    };
    let rows = (words.chunks(columns * 3).take(rows))
        .map(|row| {
            let mut spans = Vec::new();
            for cell in row.as_chunks::<3>().0 {
                // 占两格的字，后一格是空的
                if cell[0] == 0 {
                    continue;
                }
                let glyph = char::from_u32(cell[0]).filter(|c| !c.is_control());
                push(
                    &mut spans,
                    Span {
                        text: glyph.unwrap_or(' ').to_string(),
                        color: color(cell[1]),
                        back: color(cell[2]),
                        ..Span::default()
                    },
                );
            }
            spans
        })
        .collect();
    Some(Node::Raster {
        columns: columns as u16,
        rows,
    })
}

// ---------- 上下文的明细 ----------

/// 上下文用在了哪些地方（Claude Code 的 `/context`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub used: u64,
    pub max: u64,
    pub parts: Vec<Part>,
}

/// 其中一项。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Part {
    /// 程序那边的编号（`messages`、`memory_files`……），怎么写见 [`Part::label`]
    pub id: String,
    pub name: String,
    pub tokens: u64,
    /// `used`、`buffer`（给压缩留的）、`free`、`deferred`（用到才加载，不占地方）
    pub kind: String,
    /// 里面各是什么，多的在前
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<Detail>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Detail {
    pub name: String,
    pub tokens: u64,
}

impl Part {
    /// 界面上写的名字；不认识的照程序写的。
    pub fn label(&self) -> String {
        use crate::i18n::{tr, trc};
        match self.id.as_str() {
            "system_prompt" => tr("系统提示词"),
            "system_tools" => tr("系统工具"),
            "mcp_tools" => tr("MCP 工具"),
            "mcp_instructions" => tr("MCP 服务的说明"),
            "custom_agents" => tr("自定义子 agent"),
            "memory_files" => tr("记忆文件"),
            "skills" => tr("技能"),
            "messages" => trc("上下文", "消息"),
            "autocompact_buffer" | "compact_buffer" => tr("压缩预留"),
            "free_space" => tr("可用空间"),
            "mcp_tools_deferred" => tr("MCP 工具（用到才加载）"),
            "system_tools_deferred" => tr("系统工具（用到才加载）"),
            _ => &self.name,
        }
        .to_string()
    }
}

impl Usage {
    /// 小 mod 写下来的一份（`claude_mod/hooks/register.js` 的 `measure`）。
    pub fn read(file: &Value) -> Option<Usage> {
        let max = file["max"].as_u64().filter(|max| *max > 0)?;
        let details = |list: &str| -> Vec<Detail> {
            let mut list: Vec<Detail> = (file[list].as_array().into_iter().flatten())
                .map(|one| Detail {
                    name: one["name"].as_str().unwrap_or_default().to_string(),
                    tokens: one["tokens"].as_u64().unwrap_or_default(),
                })
                .filter(|one| one.tokens > 0)
                .collect();
            list.sort_by_key(|one| std::cmp::Reverse(one.tokens));
            list
        };
        // 工具按服务合起来；没载入的不占地方
        let tools = || {
            let mut servers: Vec<Detail> = Vec::new();
            let loaded = (file["tools"].as_array().into_iter().flatten())
                .filter(|tool| tool["loaded"] != false);
            for tool in loaded {
                let name = tool["server"].as_str().unwrap_or_default();
                let tokens = tool["tokens"].as_u64().unwrap_or_default();
                match servers.iter_mut().find(|server| server.name == name) {
                    Some(server) => server.tokens += tokens,
                    None => servers.push(Detail {
                        name: name.to_string(),
                        tokens,
                    }),
                }
            }
            servers.sort_by_key(|one| std::cmp::Reverse(one.tokens));
            servers
        };
        let said = |one: &Value, key: &str| one[key].as_str().unwrap_or_default().to_string();
        let mut parts: Vec<Part> = (file["parts"].as_array().into_iter().flatten())
            .map(|one| Part {
                id: said(one, "id"),
                name: said(one, "name"),
                tokens: one["tokens"].as_u64().unwrap_or_default(),
                kind: said(one, "kind"),
                more: match one["id"].as_str().unwrap_or_default() {
                    "memory_files" => details("files"),
                    "mcp_tools" => tools(),
                    "skills" => details("skills"),
                    "custom_agents" => details("agents"),
                    _ => Vec::new(),
                },
            })
            .filter(|part| part.tokens > 0)
            .collect();
        // 用掉的多的在前，后面是留着的、空着的、不占地方的
        const LAST: [&str; 3] = ["buffer", "free", "deferred"];
        let rank = |part: &Part| LAST.iter().position(|kind| part.kind == *kind);
        parts.sort_by_key(|part| (rank(part), std::cmp::Reverse(part.tokens)));
        Some(Usage {
            used: file["used"].as_u64().unwrap_or_default(),
            max,
            parts,
        })
    }
}

#[cfg(test)]
#[path = "mods_tests.rs"]
mod tests;
