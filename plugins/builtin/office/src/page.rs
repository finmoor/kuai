//! `.docx` → 一份不联网、不跑脚本的网页：标题、字号、颜色、对齐、编号、表格（含合并的格子）、图片照文件里的。
//!
//! - 样式去重写成 `<style>` 里的 `.c1`、`.c2`……，写进去的值都是自己拼的：颜色只认六位十六进制，字号、缩进只认数。
//!   文字、地址一律转义，链接只留 `http`、`https`、`mailto`。
//! - 图片写成 `data:`，合起来有上限；放不下的、浏览器不认的（EMF、WMF）画一个框，写明多大、是什么。
//! - 编号算好写成字（见 [`crate::numbering`]）。标题带 `id`（`h-1`、`h-2`……），大纲放在 [`Preview::outline`]。
//! - 正文放在 `.page` 里，它是一张纸：宽、页边距照文件的，窄屏上自己收窄。纸外面的底色是 `--desk`，各端可以在
//!   后面接一段 `<style>` 改。
//! - 不带的：页眉页脚、批注、脚注、分页、分栏、图表、浮动的位置、字体、行距。

use std::collections::HashMap;
use std::fmt::Write as _;

use fr_core::i18n::{Lang, scoped, tr};
use fr_core::outline::Heading;
use fr_core::preview::{Format, Preview};
use fr_core::{b64, files, tf};
use roxmltree::Node;

use crate::Want;
use crate::docx;
use crate::numbering::{Counters, Numbering, symbol};
use crate::pack::{Fallible, Pack, all, attr, broken, external, kid, kids, named, parse, rels};

/// 表格、文本框、修订最多套这么多层
const DEPTH_MAX: usize = 24;
/// 文件里的样式最多看这么多个
const STYLES_MAX: usize = 10_000;
/// 写出来的样式最多这么多种，再多的不写
const CLASSES_MAX: usize = 4000;
/// 一张图最大这么多字节（没有编成文字以前）
const IMAGE_MAX: usize = 6 * 1024 * 1024;

const CSS: &str = "\
html{-webkit-text-size-adjust:100%}\
body{margin:0;background:var(--desk,#fff);color:#000;font-family:system-ui,-apple-system,\"Segoe UI\",\
\"Microsoft YaHei UI\",\"PingFang SC\",\"Noto Sans CJK SC\",sans-serif;line-height:1.5}\
.page{box-sizing:border-box;margin:0 auto;background:#fff;overflow-wrap:break-word;overflow-x:auto}\
@media(max-width:640px){.page{padding:16px!important}}\
p,h1,h2,h3,h4,h5,h6{margin:0 0 .5em;white-space:pre-wrap;tab-size:4}\
h1,h2,h3,h4,h5,h6{margin-top:.8em;line-height:1.35;font-weight:600}\
h1{font-size:1.7em}h2{font-size:1.4em}h3{font-size:1.2em}h4,h5,h6{font-size:1em}\
.n,.x,.k,.r{text-indent:0}\
.n{display:inline-block;min-width:1.6em;margin-right:.35em}\
a{color:#0b57d0}\
img{max-width:100%;height:auto;vertical-align:middle;image-orientation:none}\
.x{display:inline-flex;box-sizing:border-box;align-items:center;justify-content:center;max-width:100%;\
min-width:9em;min-height:3em;padding:4px 10px;border:1px dashed #999;color:#666;font-size:12px;white-space:normal;\
vertical-align:middle}\
.k,.r{display:inline-block;position:relative;overflow:hidden;max-width:100%;vertical-align:middle}\
.k img,.r img{position:absolute;max-width:none}\
.r img{left:50%;top:50%}\
.b{margin:0 0 .5em;padding:6px 10px;border:1px solid #bbb}\
table{border-collapse:collapse;max-width:100%;margin:0 0 .8em}\
td{padding:3px 7px;vertical-align:top}\
.g>tbody>tr>td{border:1px solid #888}\
td>p:last-child,td>table:last-child,.b>p:last-child{margin-bottom:0}";

pub fn convert(pack: &mut Pack, want: &Want, images: usize) -> Fallible<Preview> {
    let _lang = scoped(Some(if want.chinese { Lang::Zh } else { Lang::En }));
    let styles = pack.read("word/styles.xml")?.unwrap_or_default();
    let numbering = pack.read("word/numbering.xml")?.unwrap_or_default();
    let links = pack
        .read("word/_rels/document.xml.rels")?
        .unwrap_or_default();
    let body_only = has_more(pack)?;
    let text = pack.must("word/document.xml")?;
    let doc = parse(&text)?;
    let body = all(doc.root(), "body").next().ok_or_else(broken)?;
    let mut page = Page {
        pack,
        styles: Styles::parse(&styles),
        numbering: Numbering::parse(&numbering),
        counters: Counters::default(),
        parts: rels(&links, "word"),
        links: external(&links),
        limit: want.limit,
        images_left: images,
        out: String::new(),
        pictures: 0,
        css: String::new(),
        classes: HashMap::new(),
        outline: Vec::new(),
        headings: 0,
        some: false,
        cut: false,
    };
    page.blocks(body, 0);
    // 一个字、一张图也没有
    if !page.some && !page.cut {
        return Ok(Preview {
            format: Format::Html,
            ..Preview::default()
        });
    }
    let text = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" \
         content=\"width=device-width,initial-scale=1\"><style>{CSS}{}{}</style></head>\
         <body><main class=\"page\">{}</main></body></html>",
        sheet_of_paper(body, &page.styles.base),
        page.css,
        page.out
    );
    Ok(Preview {
        format: Format::Html,
        text,
        cut: page.cut,
        outline: page.outline,
        body_only,
        ..Preview::default()
    })
}

/// 有没有页眉、页脚、批注：光有文件不算，里面要有字、有图。
fn has_more(pack: &mut Pack) -> Fallible<bool> {
    let names: Vec<String> = (pack.names())
        .filter(|name| {
            let name = name.strip_prefix("word/").unwrap_or("");
            name.ends_with(".xml")
                && ["header", "footer", "comments"]
                    .iter()
                    .any(|one| name.starts_with(one))
        })
        .take(20)
        .collect();
    for name in names {
        // 读不了的当没有
        let Ok(Some(text)) = pack.read(&name) else {
            continue;
        };
        let Ok(doc) = parse(&text) else {
            continue;
        };
        let some = doc.descendants().any(|node| {
            named(&node, "blip")
                || (named(&node, "t") && node.text().is_some_and(|text| !text.trim().is_empty()))
        });
        if some {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 纸的宽、页边距（照最后一节的）和正文的字号。
fn sheet_of_paper(body: Node, base: &RunLook) -> String {
    let section = kids(body, "sectPr").last();
    let read = |node: &'static str, name: &str, usual: f64| {
        let value = section.and_then(|section| kid(section, node));
        let value = value.and_then(|node| attr(&node, name)?.parse::<f64>().ok());
        // 单位是二十分之一磅
        value.map_or(usual, |value| (value / 20.0).clamp(0.0, 2000.0))
    };
    format!(
        ".page{{max-width:{}pt;padding:{}pt {}pt {}pt {}pt;font-size:{}pt}}",
        read("pgSz", "w", 595.0).max(200.0),
        read("pgMar", "top", 72.0),
        read("pgMar", "right", 90.0),
        read("pgMar", "bottom", 72.0),
        read("pgMar", "left", 90.0),
        f64::from(base.size.unwrap_or(20)) / 2.0,
    )
}

// ---------- 样式 ----------

/// 字的样子；None 是没写，看外面一层的。
#[derive(Debug, Clone, Default, PartialEq)]
struct RunLook {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    /// `rrggbb`；空的是自动
    color: Option<String>,
    back: Option<String>,
    /// 单位是半磅
    size: Option<u32>,
    /// 1 是上标，-1 是下标
    raised: Option<i8>,
    hidden: Option<bool>,
}

impl RunLook {
    fn of(props: Option<Node>) -> RunLook {
        let Some(props) = props else {
            return RunLook::default();
        };
        let value = |name: &'static str| kid(props, name).and_then(|node| attr(&node, "val"));
        let on = |name: &'static str| kid(props, name).map(|node| flag(&node));
        let back = kid(props, "shd").and_then(|shade| fill(&shade));
        let marked = value("highlight").map(|name| highlight(name).to_string());
        RunLook {
            bold: on("b"),
            italic: on("i"),
            underline: value("u").map(|kind| kind != "none"),
            strike: on("strike").or_else(|| on("dstrike")),
            color: value("color").map(|color| hex(color).unwrap_or_default()),
            back: marked.or(back),
            size: value("sz")
                .and_then(|size| size.parse().ok())
                .filter(|size| (2..=400).contains(size)),
            raised: value("vertAlign").map(|kind| match kind {
                "superscript" => 1,
                "subscript" => -1,
                _ => 0,
            }),
            hidden: on("vanish"),
        }
    }

    /// `top` 写了的盖住自己的。
    fn under(&self, top: &RunLook) -> RunLook {
        RunLook {
            bold: top.bold.or(self.bold),
            italic: top.italic.or(self.italic),
            underline: top.underline.or(self.underline),
            strike: top.strike.or(self.strike),
            color: top.color.clone().or_else(|| self.color.clone()),
            back: top.back.clone().or_else(|| self.back.clone()),
            size: top.size.or(self.size),
            raised: top.raised.or(self.raised),
            hidden: top.hidden.or(self.hidden),
        }
    }

    /// 和外面一层 `outer` 不一样的写成 CSS。
    fn css(&self, outer: &RunLook) -> String {
        let mut css = String::new();
        let differs = |mine: Option<bool>, other: Option<bool>| {
            mine.filter(|mine| *mine != other.unwrap_or(false))
        };
        if let Some(bold) = differs(self.bold, outer.bold) {
            css.push_str(if bold {
                "font-weight:bold;"
            } else {
                "font-weight:normal;"
            });
        }
        if let Some(italic) = differs(self.italic, outer.italic) {
            css.push_str(if italic {
                "font-style:italic;"
            } else {
                "font-style:normal;"
            });
        }
        let lines = |look: &RunLook| (look.underline == Some(true), look.strike == Some(true));
        if lines(self) != lines(outer) {
            css.push_str(match lines(self) {
                (true, true) => "text-decoration:underline line-through;",
                (true, false) => "text-decoration:underline;",
                (false, true) => "text-decoration:line-through;",
                // 外面一层画的线去不掉
                (false, false) => "",
            });
        }
        let blank = String::new();
        let other = outer.color.as_ref().unwrap_or(&blank);
        if let Some(color) = self.color.as_ref().filter(|color| *color != other) {
            let color = if color.is_empty() { "000000" } else { color };
            let _ = write!(css, "color:#{color};");
        }
        if self.back.as_ref().unwrap_or(&blank) != outer.back.as_ref().unwrap_or(&blank)
            && let Some(back) = self.back.as_ref().filter(|back| !back.is_empty())
        {
            let _ = write!(css, "background:#{back};");
        }
        if self.size != outer.size
            && let Some(size) = self.size
        {
            let _ = write!(css, "font-size:{}pt;", f64::from(size) / 2.0);
        }
        match self.raised {
            Some(1) => css.push_str("vertical-align:super;font-size:.7em;line-height:1;"),
            Some(-1) => css.push_str("vertical-align:sub;font-size:.7em;line-height:1;"),
            _ => {}
        }
        css
    }
}

/// 段落的样子；长度的单位是二十分之一磅。
#[derive(Debug, Clone, Default, PartialEq)]
struct ParaLook {
    align: Option<&'static str>,
    left: Option<i32>,
    /// 首行多缩进多少，负的是悬挂
    first: Option<i32>,
    back: Option<String>,
    /// 编号、第几级；编号是空的是「不编号」
    num: Option<(String, Option<usize>)>,
}

impl ParaLook {
    fn of(props: Option<Node>) -> ParaLook {
        let Some(props) = props else {
            return ParaLook::default();
        };
        let value = |name: &'static str| kid(props, name).and_then(|node| attr(&node, "val"));
        let indent = kid(props, "ind");
        let length = |names: [&str; 2]| {
            let node = indent.as_ref()?;
            let text = names.iter().find_map(|name| attr(node, name))?;
            let value = text.parse::<f64>().ok()?;
            Some(value.clamp(-20_000.0, 20_000.0) as i32)
        };
        // 照字数写的（`firstLineChars="200"` 是两个字）优先，一个字按 10.5 磅算
        let chars = |name: &str| {
            let count = attr(indent.as_ref()?, name)?.parse::<f64>().ok()?;
            Some((count.clamp(-5000.0, 5000.0) * 2.1) as i32).filter(|value| *value != 0)
        };
        let hanging = chars("hangingChars").or_else(|| length(["hanging", "hanging"]));
        let first = chars("firstLineChars").or_else(|| length(["firstLine", "firstLine"]));
        ParaLook {
            align: value("jc").map(|kind| match kind {
                "center" => "center",
                "right" | "end" => "right",
                "both" | "distribute" => "justify",
                _ => "left",
            }),
            left: chars("leftChars").or_else(|| length(["left", "start"])),
            first: hanging.map(|hanging| -hanging).or(first),
            back: kid(props, "shd").and_then(|shade| fill(&shade)),
            num: kid(props, "numPr").map(|list| {
                let value =
                    |name: &'static str| kid(list, name).and_then(|node| attr(&node, "val"));
                let num = value("numId").filter(|num| *num != "0").unwrap_or_default();
                (
                    num.to_string(),
                    value("ilvl").and_then(|level| level.parse().ok()),
                )
            }),
        }
    }

    fn under(&self, top: &ParaLook) -> ParaLook {
        ParaLook {
            align: top.align.or(self.align),
            left: top.left.or(self.left),
            first: top.first.or(self.first),
            back: top.back.clone().or_else(|| self.back.clone()),
            num: top.num.clone().or_else(|| self.num.clone()),
        }
    }

    fn css(&self) -> String {
        let mut css = String::new();
        if let Some(align) = self.align.filter(|align| *align != "left") {
            let _ = write!(css, "text-align:{align};");
        }
        let points = |value: i32| f64::from(value) / 20.0;
        let (left, first) = (self.left.unwrap_or(0), self.first.unwrap_or(0));
        if left != 0 {
            let _ = write!(css, "margin-left:{}pt;", points(left));
        }
        if first != 0 {
            let _ = write!(css, "text-indent:{}pt;", points(first));
        }
        if let Some(back) = self.back.as_ref().filter(|back| !back.is_empty()) {
            let _ = write!(css, "background:#{back};");
        }
        css
    }
}

fn flag(node: &Node) -> bool {
    !matches!(attr(node, "val"), Some("0" | "false" | "off"))
}

/// 六位十六进制的颜色；`auto` 这样的是 None。
fn hex(color: &str) -> Option<String> {
    (color.len() == 6 && color.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| color.to_ascii_lowercase())
}

/// 底纹的颜色；空的是没有。
fn fill(shade: &Node) -> Option<String> {
    Some(attr(shade, "fill").and_then(hex).unwrap_or_default())
}

fn highlight(name: &str) -> &'static str {
    match name {
        "yellow" => "ffff00",
        "green" => "00ff00",
        "cyan" => "00ffff",
        "magenta" => "ff00ff",
        "blue" => "0000ff",
        "red" => "ff0000",
        "darkBlue" => "000080",
        "darkCyan" => "008080",
        "darkGreen" => "008000",
        "darkMagenta" => "800080",
        "darkRed" => "800000",
        "darkYellow" => "808000",
        "darkGray" => "808080",
        "lightGray" => "c0c0c0",
        "black" => "000000",
        _ => "",
    }
}

/// 算好的一个样式：基于谁的已经并进来了。
#[derive(Debug, Clone, Default)]
struct Style {
    heading: Option<usize>,
    para: ParaLook,
    run: RunLook,
    table: TableLook,
}

/// 表格的样式：画不画线，头一行、头一列、隔行的底色和字。
#[derive(Debug, Clone, Default)]
struct TableLook {
    ruled: Option<bool>,
    parts: HashMap<String, (String, RunLook)>,
}

#[derive(Default)]
struct Styles {
    known: HashMap<String, Style>,
    /// 正文：文件的默认加上默认的段落样式
    base: RunLook,
    /// 没写样式的段落用的
    usual: String,
}

impl Styles {
    fn parse(text: &str) -> Styles {
        let mut out = Styles::default();
        let Ok(doc) = parse(text) else {
            return out;
        };
        let nodes: HashMap<&str, Node> = all(doc.root(), "style")
            .take(STYLES_MAX)
            .filter_map(|style| Some((attr(&style, "styleId")?, style)))
            .collect();
        for (id, node) in &nodes {
            // 从最底下的往上盖；写坏的文件里可能绕成圈
            let mut chain = vec![*node];
            while let Some(base) = (chain.last())
                .and_then(|node| kid(*node, "basedOn"))
                .and_then(|base| nodes.get(attr(&base, "val")?))
                .filter(|_| chain.len() < 12)
            {
                chain.push(*base);
            }
            let mut style = Style {
                heading: docx::heading_of(*node, &nodes),
                ..Style::default()
            };
            for node in chain.iter().rev() {
                style.para = style.para.under(&ParaLook::of(kid(*node, "pPr")));
                style.run = style.run.under(&RunLook::of(kid(*node, "rPr")));
                table_look(*node, &mut style.table);
            }
            // 样式里没写第几级的编号，看编号表里哪一级用它
            out.known.insert(id.to_string(), style);
        }
        let usual = nodes.values().find(|node| {
            attr(node, "type") == Some("paragraph")
                && matches!(attr(node, "default"), Some("1" | "true"))
        });
        out.usual = usual
            .and_then(|node| attr(node, "styleId"))
            .unwrap_or_default()
            .to_string();
        let defaults = (all(doc.root(), "rPrDefault").next()).and_then(|node| kid(node, "rPr"));
        out.base = RunLook::of(defaults);
        if let Some(style) = out.known.get(&out.usual) {
            out.base = out.base.under(&style.run);
        }
        out
    }

    fn get(&self, id: Option<&str>) -> Style {
        let id = id.filter(|id| self.known.contains_key(*id));
        self.known
            .get(id.unwrap_or(&self.usual))
            .cloned()
            .unwrap_or_default()
    }
}

/// 表格样式里写的盖上去。
fn table_look(style: Node, look: &mut TableLook) {
    if let Some(ruled) = kid(style, "tblPr").and_then(ruled) {
        look.ruled = Some(ruled);
    }
    for part in kids(style, "tblStylePr") {
        let Some(kind) = attr(&part, "type") else {
            continue;
        };
        let back =
            (kid(part, "tcPr").and_then(|props| kid(props, "shd"))).and_then(|shade| fill(&shade));
        let run = RunLook::of(kid(part, "rPr"));
        let entry = look.parts.entry(kind.to_string()).or_default();
        entry.0 = back.unwrap_or_else(|| std::mem::take(&mut entry.0));
        entry.1 = entry.1.under(&run);
    }
}

/// 表格（或格子）的属性里写没写边框，画不画线。
fn ruled(props: Node) -> Option<bool> {
    let borders = kid(props, "tblBorders").or_else(|| kid(props, "tcBorders"))?;
    Some(
        (borders.children().filter(Node::is_element))
            .any(|side| !matches!(attr(&side, "val"), None | Some("nil" | "none"))),
    )
}

// ---------- 写网页 ----------

struct Page<'p> {
    pack: &'p mut Pack,
    styles: Styles,
    numbering: Numbering,
    counters: Counters,
    /// 关系的编号 → 包里的文件、外面的地址
    parts: Vec<(String, String)>,
    links: HashMap<String, String>,
    /// 图片以外的最多这么多字节
    limit: usize,
    /// 图片还能放多少
    images_left: usize,
    out: String,
    /// `out` 里图片占了多少
    pictures: usize,
    css: String,
    /// 写过的样式 → 第几个
    classes: HashMap<String, usize>,
    outline: Vec<Heading>,
    headings: u32,
    /// 有字，或者有图
    some: bool,
    cut: bool,
}

/// 一段里的内容：样子一样的连成一截。
#[derive(Default)]
struct Line<'a, 'i> {
    spans: Vec<(String, String)>,
    /// 只有字，大纲用
    text: String,
    /// 文本框：放在这一段后面
    boxes: Vec<Node<'a, 'i>>,
    pictures: usize,
}

impl Line<'_, '_> {
    fn push(&mut self, css: &str, html: &str) {
        match self.spans.last_mut() {
            Some((last, text)) if last == css => text.push_str(html),
            _ => self.spans.push((css.to_string(), html.to_string())),
        }
    }
}

fn escape(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
}

fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    escape(text, &mut out);
    out
}

impl Page<'_> {
    /// 图片以外的写了多少。
    fn over(&self) -> bool {
        self.out.len() - self.pictures + self.css.len() > self.limit
    }

    /// 一种样式的类名，前面带着空格和引号外面的写法：` class="c3"`；没有样式是空的。
    fn class(&mut self, css: &str, more: &str) -> String {
        let own = match css.is_empty() {
            true => String::new(),
            false => {
                let next = self.classes.len() + 1;
                let at = match self.classes.get(css) {
                    Some(at) => Some(*at),
                    None if next > CLASSES_MAX => None,
                    None => {
                        self.classes.insert(css.to_string(), next);
                        let _ = write!(self.css, ".c{next}{{{css}}}");
                        Some(next)
                    }
                };
                at.map(|at| format!("c{at}")).unwrap_or_default()
            }
        };
        let names: Vec<&str> = [more, own.as_str()]
            .into_iter()
            .filter(|name| !name.is_empty())
            .collect();
        match names.is_empty() {
            true => String::new(),
            false => format!(" class=\"{}\"", names.join(" ")),
        }
    }

    /// 一截样子一样的。
    fn span(&mut self, css: &str, html: &str, out: &mut String) {
        let class = self.class(css, "");
        match class.is_empty() {
            true => out.push_str(html),
            false => {
                let _ = write!(out, "<span{class}>{html}</span>");
            }
        }
    }

    /// `parent` 里的各块，照先后写；写到上限就停在上一块。
    fn blocks(&mut self, parent: Node, depth: usize) {
        if depth > DEPTH_MAX {
            return;
        }
        let mut nodes = Vec::new();
        docx::flatten(parent, &mut nodes, 0);
        for node in nodes {
            if self.cut {
                return;
            }
            let keep = (self.out.len(), self.pictures, self.outline.len());
            if named(&node, "p") {
                self.paragraph(node, depth);
            } else if named(&node, "tbl") {
                self.table(node, depth);
            }
            if self.over() {
                // 表格自己收过尾的留着
                if !self.cut {
                    self.out.truncate(keep.0);
                    self.pictures = keep.1;
                    self.outline.truncate(keep.2);
                }
                self.cut = true;
            }
        }
    }

    fn paragraph(&mut self, node: Node, depth: usize) {
        let props = kid(node, "pPr");
        let id = props
            .and_then(|props| kid(props, "pStyle"))
            .and_then(|style| attr(&style, "val"));
        let style = self.styles.get(id);
        let own = ParaLook::of(props);
        let mut look = style.para.under(&own);
        let heading = match props.and_then(docx::outline) {
            Some(level) => (level <= 6).then_some(level),
            None => style.heading,
        };
        let label = (look.num.clone())
            .filter(|(num, _)| !num.is_empty())
            .and_then(|(num, level)| {
                let level =
                    level.unwrap_or_else(|| self.numbering.level_of(&num, id.unwrap_or_default()));
                // 编号表里各级的缩进不照抄：自己没写的一级缩两个字
                if heading.is_none() && look.left.is_none() {
                    look.left = Some(420 * (level.min(8) as i32 + 1));
                    look.first = Some(-420);
                }
                self.numbering.next(&mut self.counters, &num, level)
            });
        let base = self.styles.base.under(&style.run);
        let mut line = Line::default();
        self.inline(node, &base, &mut line, 0);
        let pictures = line.pictures;
        let mut css = look.css();
        css.push_str(&base.css(&self.styles.base));
        // 标题自带的粗细只在样式里没写大小时用
        if heading.is_some() && base.size != self.styles.base.size && base.bold != Some(true) {
            css.push_str("font-weight:normal;");
        }
        let text = fr_core::outline::one_line(&line.text);
        let class = self.class(&css, "");
        let tag = heading.map_or("p".to_string(), |level| format!("h{level}"));
        let _ = write!(self.out, "<{tag}{class}");
        if let Some(level) = heading {
            let name = match &label {
                Some(label) if !text.is_empty() => format!("{label} {text}"),
                _ => text.clone(),
            };
            let nth = self.headings;
            self.headings += 1;
            let id = format!("h-{}", nth + 1);
            let _ = write!(self.out, " id=\"{id}\"");
            if !name.is_empty() {
                self.outline.push(Heading {
                    level: level as u8,
                    text: name,
                    nth,
                    id,
                    ..Heading::default()
                });
            }
        }
        self.out.push('>');
        if let Some(label) = &label {
            self.out.push_str("<span class=\"n\">");
            escape(label, &mut self.out);
            self.out.push_str("</span>");
        }
        if line.spans.is_empty() {
            // 空着的一行照样占一行
            self.out.push_str("<br>");
        }
        let mut out = std::mem::take(&mut self.out);
        for (css, html) in &line.spans {
            self.span(css, html, &mut out);
        }
        self.out = out;
        self.pictures += pictures;
        let _ = write!(self.out, "</{tag}>");
        self.some |= !text.is_empty() || pictures > 0;
        for one in line.boxes {
            let at = self.out.len();
            self.out.push_str("<div class=\"b\">");
            let inside = self.out.len();
            self.blocks(one, depth + 1);
            match self.out.len() == inside {
                true => self.out.truncate(at),
                false => self.out.push_str("</div>"),
            }
        }
    }

    /// 一段里的字、图、链接。`base` 是这一段自己的样子。
    fn inline<'a, 'i>(
        &mut self,
        node: Node<'a, 'i>,
        base: &RunLook,
        line: &mut Line<'a, 'i>,
        depth: usize,
    ) {
        if depth > DEPTH_MAX {
            return;
        }
        for child in node.children().filter(Node::is_element) {
            match child.tag_name().name() {
                "r" => self.run(child, base, line, depth),
                "hyperlink" => {
                    let url = (attr(&child, "id").and_then(|id| self.links.get(id)))
                        .and_then(|url| safe_url(url));
                    let from = line.spans.len();
                    // 另起一截，不和前面的并在一起
                    line.spans.push((String::new(), String::new()));
                    self.inline(child, base, line, depth + 1);
                    let inside: Vec<_> = line
                        .spans
                        .drain(from..)
                        .filter(|one| !one.1.is_empty())
                        .collect();
                    let mut html = String::new();
                    for (css, text) in inside {
                        self.span(&css, &text, &mut html);
                    }
                    if html.is_empty() {
                        continue;
                    }
                    if let Some(url) = url {
                        html = format!(
                            "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{html}</a>",
                            escaped(&url)
                        );
                    }
                    line.push("", &html);
                }
                "del" | "moveFrom" | "pPr" | "rPr" | "Fallback" => {}
                // 公式：分数、上下标写得出来，别的连成一行
                "f" => {
                    let part = |name| kid(child, name);
                    if let (Some(top), Some(bottom)) = (part("num"), part("den")) {
                        self.inline(top, base, line, depth + 1);
                        line.push("", "/");
                        line.text.push('/');
                        self.inline(bottom, base, line, depth + 1);
                    }
                }
                "sup" | "sub" => {
                    let look = RunLook {
                        raised: Some(if child.tag_name().name() == "sup" {
                            1
                        } else {
                            -1
                        }),
                        ..base.clone()
                    };
                    self.inline(child, &look, line, depth + 1);
                }
                _ => self.inline(child, base, line, depth + 1),
            }
        }
    }

    fn run<'a, 'i>(
        &mut self,
        node: Node<'a, 'i>,
        base: &RunLook,
        line: &mut Line<'a, 'i>,
        depth: usize,
    ) {
        let props = kid(node, "rPr");
        let named_style = props
            .and_then(|props| kid(props, "rStyle"))
            .and_then(|style| attr(&style, "val"));
        let mut look = base.clone();
        if let Some(style) = named_style.and_then(|id| self.styles.known.get(id)) {
            look = look.under(&style.run);
        }
        look = look.under(&RunLook::of(props));
        if look.hidden == Some(true) {
            return;
        }
        // 段落自己的写在段落上了；上下标没有写在段落上的
        let outer = RunLook {
            raised: None,
            ..base.clone()
        };
        let css = look.css(&outer);
        self.pieces(node, &css, line, depth);
    }

    /// 一个文字块里的各样。
    fn pieces<'a, 'i>(
        &mut self,
        node: Node<'a, 'i>,
        css: &str,
        line: &mut Line<'a, 'i>,
        depth: usize,
    ) {
        if depth > DEPTH_MAX {
            return;
        }
        for child in node.children().filter(Node::is_element) {
            match child.tag_name().name() {
                "t" => {
                    let text = child.text().unwrap_or_default();
                    line.text.push_str(text);
                    line.push(css, &escaped(text));
                }
                "tab" => {
                    line.text.push(' ');
                    line.push(css, "\t");
                }
                "br" | "cr" => {
                    // 换页的不算
                    if !matches!(attr(&child, "type"), Some("page" | "column")) {
                        line.text.push(' ');
                        line.push(css, "<br>");
                    }
                }
                "noBreakHyphen" => {
                    line.text.push('-');
                    line.push(css, "&#8209;");
                }
                "sym" => {
                    let code =
                        attr(&child, "char").and_then(|code| u32::from_str_radix(code, 16).ok());
                    if let Some(ch) = code.and_then(symbol) {
                        line.text.push(ch);
                        line.push(css, ch.encode_utf8(&mut [0; 4]));
                    }
                }
                "drawing" | "pict" | "object" => self.drawing(child, line),
                // 同一样东西给新旧版本各存了一份：要新的
                "AlternateContent" => {
                    if let Some(choice) = kid(child, "Choice") {
                        self.pieces(choice, css, line, depth + 1);
                    }
                }
                "ruby" => {
                    if let Some(base) = kid(child, "rubyBase") {
                        for run in kids(base, "r") {
                            self.pieces(run, css, line, depth + 1);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// 图、文本框、图表。
    fn drawing<'a, 'i>(&mut self, node: Node<'a, 'i>, line: &mut Line<'a, 'i>) {
        // 文本框里面的由它自己的段落去写
        let boxed = |one: &Node| {
            (one.ancestors().skip(1))
                .take_while(|above| *above != node)
                .any(|above| named(&above, "txbxContent"))
        };
        let alt = all(node, "docPr")
            .next()
            .and_then(|props| attr(&props, "descr"))
            .unwrap_or_default();
        let whole = all(node, "extent")
            .next()
            .and_then(|size| size_of(&size, "cx", "cy"));
        let blips: Vec<Node> = (node.descendants())
            .filter(|one| named(one, "blip") || named(one, "imagedata"))
            .filter(|one| !boxed(one))
            .collect();
        for blip in &blips {
            let id = attr(blip, "embed").or_else(|| attr(blip, "id"));
            let picture = blip.ancestors().find(|above| named(above, "pic"));
            let inner = picture.and_then(|picture| all(picture, "xfrm").next());
            let own = inner
                .and_then(|frame| kid(frame, "ext"))
                .and_then(|size| size_of(&size, "cx", "cy"));
            let size = if blips.len() == 1 { whole.or(own) } else { own };
            let shape = blip.ancestors().find(|above| named(above, "shape"));
            let size = size.or_else(|| css_size(attr(&shape?, "style")?));
            let turn = inner
                .and_then(|frame| attr(&frame, "rot")?.parse::<f64>().ok())
                .unwrap_or(0.0);
            let crop = blip.parent().and_then(|parent| kid(parent, "srcRect"));
            let html = self.image(id, size, alt, turn / 60_000.0, crop);
            line.pictures += html.len();
            line.push("", &html);
        }
        for one in all(node, "txbxContent").filter(|one| !boxed(one)) {
            line.boxes.push(one);
        }
        if all(node, "chart").next().is_some() {
            let html = missing(tr("图表未显示"), whole);
            line.pictures += html.len();
            line.push("", &html);
        }
    }

    /// 一张图；放不下、认不出的画一个框。`turn` 是顺时针转多少度。
    fn image(
        &mut self,
        id: Option<&str>,
        size: Option<(f64, f64)>,
        alt: &str,
        turn: f64,
        crop: Option<Node>,
    ) -> String {
        let part = id.and_then(|id| self.parts.iter().find(|(known, _)| known == id));
        let Some(path) = part.map(|(_, path)| path.clone()) else {
            return missing(tr("图片未显示"), size);
        };
        let most = (self.images_left / 4 * 3).min(IMAGE_MAX);
        let bytes = match self.pack.bytes(&path, most) {
            Ok(Some(Ok(bytes))) => bytes,
            Ok(Some(Err(full))) => {
                let big = tf!("图片未显示 · {why}", why = files::human_size(full));
                return missing(&big, size);
            }
            _ => return missing(tr("图片未显示"), size),
        };
        let Some(kind) = kind_of(&bytes) else {
            let kind = path.rsplit('.').next().unwrap_or_default().to_uppercase();
            let short = kind.len() <= 5 && kind.bytes().all(|byte| byte.is_ascii_alphanumeric());
            let text = match short {
                true => tf!("图片未显示 · {why}", why = kind),
                false => tr("图片未显示").to_string(),
            };
            return missing(&text, size);
        };
        let data = b64::encode(&bytes);
        self.images_left = self.images_left.saturating_sub(data.len());
        let alt = escaped(alt);
        let img = |style: &str| {
            format!("<img src=\"data:image/{kind};base64,{data}\" alt=\"{alt}\" style=\"{style}\">")
        };
        let Some((width, height)) = size else {
            return img("");
        };
        let edge = |name: &str| {
            let value = crop.and_then(|crop| attr(&crop, name)?.parse::<f64>().ok());
            (value.unwrap_or(0.0) / 100_000.0).clamp(0.0, 0.95)
        };
        let (left, top) = (edge("l"), edge("t"));
        let (wide, high) = (1.0 - left - edge("r"), 1.0 - top - edge("b"));
        let turn = turn.rem_euclid(360.0);
        if (0.5..359.5).contains(&turn) {
            // 横过来的占的地方也横过来
            let across = (45.0..135.0).contains(&turn) || (225.0..315.0).contains(&turn);
            let (w, h) = if across {
                (height, width)
            } else {
                (width, height)
            };
            return format!(
                "<span class=\"r\" style=\"width:{w:.0}px;height:{h:.0}px\">{}</span>",
                img(&format!(
                    "width:{width:.0}px;height:{height:.0}px;transform:translate(-50%,-50%) rotate({turn:.1}deg)"
                ))
            );
        }
        if (wide < 0.999 || high < 0.999) && wide > 0.01 && high > 0.01 {
            return format!(
                "<span class=\"k\" style=\"width:{width:.0}px;aspect-ratio:{width:.0}/{height:.0}\">{}</span>",
                img(&format!(
                    "width:{:.2}%;height:{:.2}%;left:{:.2}%;top:{:.2}%",
                    100.0 / wide,
                    100.0 / high,
                    -left / wide * 100.0,
                    -top / high * 100.0
                ))
            );
        }
        img(&format!(
            "width:{width:.0}px;aspect-ratio:{width:.0}/{height:.0}"
        ))
    }

    fn table(&mut self, node: Node, depth: usize) {
        let props = kid(node, "tblPr");
        let value = |name: &'static str| props.and_then(|props| kid(props, name));
        let id = value("tblStyle").and_then(|style| attr(&style, "val"));
        let style = id
            .and_then(|id| self.styles.known.get(id))
            .map(|style| style.table.clone());
        let style = style.unwrap_or_default();
        let grid = Grid::of(node);
        let has_lines = props.and_then(ruled).or(style.ruled).unwrap_or(false)
            || (grid.cells()).any(|cell| kid(cell.node, "tcPr").and_then(ruled) == Some(true));

        let mut css = String::new();
        let total: f64 = grid.widths.iter().sum();
        let width = value("tblW").and_then(|width| {
            let number = attr(&width, "w")?
                .trim_end_matches('%')
                .parse::<f64>()
                .ok()?;
            match attr(&width, "type") {
                Some("pct") if number > 0.0 => {
                    Some(format!("{:.0}%", (number / 50.0).clamp(1.0, 100.0)))
                }
                Some("dxa") if number > 0.0 => {
                    Some(format!("{:.0}pt", (number / 20.0).min(2000.0)))
                }
                _ => None,
            }
        });
        if let Some(width) =
            width.or_else(|| (total > 0.0).then(|| format!("{:.0}pt", (total / 20.0).min(2000.0))))
        {
            let _ = write!(css, "width:{width};");
        }
        if value("jc").and_then(|align| attr(&align, "val")) == Some("center") {
            css.push_str("margin-left:auto;margin-right:auto;");
        }
        let class = self.class(&css, if has_lines { "g" } else { "" });
        let _ = write!(self.out, "<table{class}>");
        if total > 0.0 {
            self.out.push_str("<colgroup>");
            for width in &grid.widths {
                let _ = write!(
                    self.out,
                    "<col style=\"width:{:.2}%\">",
                    width / total * 100.0
                );
            }
            self.out.push_str("</colgroup>");
        }
        self.out.push_str("<tbody>");
        let looks = Looks::of(value("tblLook"));
        for (at, row) in grid.rows.iter().enumerate() {
            let keep = (self.out.len(), self.pictures, self.outline.len());
            self.out.push_str("<tr>");
            for cell in row.iter().filter(|cell| cell.tall > 0) {
                self.cell(cell, looks.parts(at, cell.col), &style, depth);
            }
            self.out.push_str("</tr>");
            if self.over() && !self.cut {
                self.out.truncate(keep.0);
                self.pictures = keep.1;
                self.outline.truncate(keep.2);
                self.cut = true;
            }
            if self.cut {
                break;
            }
        }
        self.out.push_str("</tbody></table>");
    }

    fn cell(&mut self, cell: &Cell, parts: Vec<&str>, style: &TableLook, depth: usize) {
        let props = kid(cell.node, "tcPr");
        let (mut back, mut run) = (String::new(), RunLook::default());
        for part in parts {
            if let Some((fill, look)) = style.parts.get(part) {
                if !fill.is_empty() {
                    back = fill.clone();
                }
                run = run.under(look);
            }
        }
        let own = props
            .and_then(|props| kid(props, "shd"))
            .and_then(|shade| fill(&shade));
        if let Some(own) = own {
            back = own;
        }
        let mut css = run.css(&RunLook::default());
        if !back.is_empty() {
            let _ = write!(css, "background:#{back};");
        }
        match props
            .and_then(|props| kid(props, "vAlign"))
            .and_then(|align| attr(&align, "val"))
        {
            Some("center") => css.push_str("vertical-align:middle;"),
            Some("bottom") => css.push_str("vertical-align:bottom;"),
            _ => {}
        }
        let class = self.class(&css, "");
        let _ = write!(self.out, "<td{class}");
        if cell.span > 1 {
            let _ = write!(self.out, " colspan=\"{}\"", cell.span);
        }
        if cell.tall > 1 {
            let _ = write!(self.out, " rowspan=\"{}\"", cell.tall);
        }
        self.out.push('>');
        self.blocks(cell.node, depth + 1);
        self.out.push_str("</td>");
    }
}

/// 表格的格子，照列对好。
struct Grid<'a, 'i> {
    rows: Vec<Vec<Cell<'a, 'i>>>,
    /// 各列多宽
    widths: Vec<f64>,
}

struct Cell<'a, 'i> {
    node: Node<'a, 'i>,
    col: usize,
    span: usize,
    /// 占几行；0 是被上面的盖住
    tall: usize,
}

impl<'a, 'i> Grid<'a, 'i> {
    fn of(table: Node<'a, 'i>) -> Grid<'a, 'i> {
        let widths = (kid(table, "tblGrid").into_iter())
            .flat_map(|grid| kids(grid, "gridCol"))
            .take(200)
            .filter_map(|col| attr(&col, "w")?.parse::<f64>().ok())
            .map(|width| width.clamp(0.0, 100_000.0))
            .collect();
        let mut nodes = Vec::new();
        docx::flatten(table, &mut nodes, 0);
        let mut rows: Vec<Vec<Cell>> = Vec::new();
        // 各列正竖着合并的：起头的在第几行、第几个，接到了第几行
        let mut open: HashMap<usize, (usize, usize, usize)> = HashMap::new();
        for (at, row) in (nodes.into_iter().filter(|row| named(row, "tr"))).enumerate() {
            let mut cells = Vec::new();
            docx::flatten(row, &mut cells, 0);
            let number = |node: Node| {
                let value = attr(&node, "val").and_then(|value| value.parse::<usize>().ok());
                value.unwrap_or(1).clamp(1, 200)
            };
            // 这一行前面空着几列
            let skipped = kid(row, "trPr").and_then(|props| kid(props, "gridBefore"));
            let (mut col, mut line) = (skipped.map_or(0, number), Vec::new());
            for node in cells.into_iter().filter(|cell| named(cell, "tc")) {
                let props = kid(node, "tcPr");
                let span = props
                    .and_then(|props| kid(props, "gridSpan"))
                    .map_or(1, number);
                let merge = props.and_then(|props| kid(props, "vMerge"));
                let starts = merge.is_some_and(|merge| attr(&merge, "val") == Some("restart"));
                let above = open.get_mut(&col).filter(|above| above.2 + 1 == at);
                let mut tall = 1;
                match (merge, above) {
                    (Some(_), Some(above)) if !starts => {
                        above.2 = at;
                        let head = &mut rows[above.0][above.1];
                        head.tall += 1;
                        tall = 0;
                    }
                    // 上面没有起头的（写坏的）当起头的
                    (Some(_), _) => drop(open.insert(col, (at, line.len(), at))),
                    (None, _) => drop(open.remove(&col)),
                }
                line.push(Cell {
                    node,
                    col,
                    span,
                    tall,
                });
                col += span;
            }
            rows.push(line);
        }
        Grid { rows, widths }
    }

    fn cells(&self) -> impl Iterator<Item = &Cell<'a, 'i>> {
        self.rows.iter().flatten()
    }
}

/// 表格样式的哪几部分用得上。
struct Looks {
    head: bool,
    first: bool,
    bands: bool,
}

impl Looks {
    fn of(node: Option<Node>) -> Looks {
        let bits = (node.as_ref())
            .and_then(|node| u32::from_str_radix(attr(node, "val")?, 16).ok())
            .unwrap_or(0);
        let on = |name: &str, bit: u32| match node.as_ref().and_then(|node| attr(node, name)) {
            Some(value) => matches!(value, "1" | "true"),
            None => bits & bit != 0,
        };
        Looks {
            head: on("firstRow", 0x20),
            first: on("firstColumn", 0x80),
            bands: node.is_some() && !on("noHBand", 0x200),
        }
    }

    /// 后面的盖住前面的。
    fn parts(&self, row: usize, col: usize) -> Vec<&'static str> {
        let mut parts = vec!["wholeTable"];
        let head = usize::from(self.head);
        if self.bands && row >= head {
            parts.push(if (row - head).is_multiple_of(2) {
                "band1Horz"
            } else {
                "band2Horz"
            });
        }
        if self.first && col == 0 {
            parts.push("firstCol");
        }
        if self.head && row == 0 {
            parts.push("firstRow");
        }
        parts
    }
}

/// 图没显示出来的地方：照它的大小画一个框（太大的收小些）。
fn missing(text: &str, size: Option<(f64, f64)>) -> String {
    let style = size.map_or(String::new(), |(width, height)| {
        format!(
            " style=\"width:{:.0}px;height:{:.0}px\"",
            width.min(800.0),
            height.min(400.0)
        )
    });
    format!("<span class=\"x\"{style}>{}</span>", escaped(text))
}

/// 大小（EMU，一像素 9525）。
fn size_of(node: &Node, width: &str, height: &str) -> Option<(f64, f64)> {
    let read = |name: &str| attr(node, name)?.parse::<f64>().ok();
    let (width, height) = (read(width)? / 9525.0, read(height)? / 9525.0);
    let fine = |value: f64| (1.0..=20_000.0).contains(&value);
    (fine(width) && fine(height)).then_some((width, height))
}

/// 老写法（VML）的 `style="width:200pt;height:100pt"`。
fn css_size(style: &str) -> Option<(f64, f64)> {
    let read = |name: &str| {
        let value = (style.split(';').filter_map(|one| one.split_once(':')))
            .find(|(key, _)| key.trim() == name)?
            .1;
        let points = value.trim().strip_suffix("pt")?.parse::<f64>().ok()? * 4.0 / 3.0;
        (1.0..=20_000.0).contains(&points).then_some(points)
    };
    Some((read("width")?, read("height")?))
}

/// 浏览器认的图片：看内容，不看扩展名。
fn kind_of(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("gif"),
        [b'B', b'M', ..] => Some("bmp"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("webp"),
        _ => None,
    }
}

/// 只留网址、邮件地址。
fn safe_url(url: &str) -> Option<String> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    let known = ["http://", "https://", "mailto:"]
        .iter()
        .any(|start| lower.starts_with(start));
    (known && url.len() <= 4000 && !url.chars().any(char::is_control)).then(|| url.to_string())
}

#[cfg(test)]
mod tests;
