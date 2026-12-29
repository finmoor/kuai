//! 表格在文件里的样子（[`Look`]）：样式表里的字体、底色、对齐、数字格式，工作表里的合并、列宽行高、隐藏、冻结。
//! 照格子去重成一张表，格子里只写编号。
//!
//! 不带的：边框、条件格式、「套用表格格式」的配色（文件里只写名字，颜色在 Excel 里）、一格里几种字体。

use std::collections::HashMap;

use fr_core::preview::{Align, CellStyle, Look, Merge, Sheet, Valign};
use roxmltree::Node;

use crate::numfmt::{self, NumFmt, PALETTE, Shown};
use crate::pack::{all, attr, kid, kids, parse};

/// 用到的样式最多这么多种，再多的照默认
const STYLES_MAX: usize = 4000;
/// 样式表里各样最多看这么多个（Excel 自己的上限）
const FORMATS_MAX: usize = 65_536;
/// 合并的格子最多看这么多块
const MERGES_MAX: usize = 20_000;
/// 合并的格子可以伸到有字的格子外面几列、几行；再多的（整行合并）截到有字的地方
const REACH: (usize, usize) = (30, 100);
/// Excel 默认的行高（磅）
const ROW_HEIGHT: f64 = 15.0;

/// 格子里的值是哪一种：没写对齐的照它靠边。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Text,
    Number,
    Date,
    /// 真假、出错
    Flag,
}

/// 样式表。
#[derive(Default)]
pub struct Styles {
    /// 格子的 `s` 是第几个
    formats: Vec<Format>,
}

#[derive(Default, Clone)]
struct Format {
    style: CellStyle,
    /// 没写对齐
    general: bool,
    number: Option<std::rc::Rc<NumFmt>>,
}

impl Styles {
    /// `theme` 是主题文件（没有是空的）；`chinese`：日期照中文的写法。
    pub fn parse(styles: &str, theme: &str, chinese: bool) -> Styles {
        let Ok(doc) = parse(styles) else {
            return Styles::default();
        };
        let root = doc.root();
        let colors = Colors::parse(root, theme);
        let list = |outer: &'static str, one: &'static str| -> Vec<Node> {
            let list = all(root, outer).next();
            list.map_or(Vec::new(), |list| {
                kids(list, one).take(FORMATS_MAX).collect()
            })
        };
        let fonts = list("fonts", "font");
        let size = |font: &Node| -> Option<f64> {
            let size = kid(*font, "sz").and_then(|size| attr(&size, "val"))?;
            size.parse().ok().filter(|size| *size > 0.0)
        };
        let base = fonts.first().and_then(size).unwrap_or(11.0);
        let fonts: Vec<CellStyle> = (fonts.iter())
            .map(|font| {
                let on = |name: &'static str| {
                    kid(*font, name).is_some_and(|flag| {
                        !matches!(attr(&flag, "val"), Some("0" | "false" | "none"))
                    })
                };
                let percent = (size(font).unwrap_or(base) / base * 100.0).round();
                CellStyle {
                    bold: on("b"),
                    italic: on("i"),
                    underline: on("u"),
                    strike: on("strike"),
                    size: if percent == 100.0 {
                        0
                    } else {
                        percent.clamp(10.0, 2000.0) as u16
                    },
                    color: (kid(*font, "color").and_then(|color| colors.text(&color)))
                        .unwrap_or_default(),
                    ..CellStyle::default()
                }
            })
            .collect();
        let fills: Vec<String> = (list("fills", "fill").into_iter())
            .map(|fill| fill_of(fill, &colors).unwrap_or_default())
            .collect();
        let codes: HashMap<u32, &str> = all(root, "numFmt")
            .filter_map(|one| {
                Some((
                    attr(&one, "numFmtId")?.parse().ok()?,
                    attr(&one, "formatCode")?,
                ))
            })
            .collect();
        let mut known: HashMap<u32, Option<std::rc::Rc<NumFmt>>> = HashMap::new();
        let formats = (list("cellXfs", "xf").into_iter())
            .map(|xf| {
                let at = |name: &str| attr(&xf, name).and_then(|id| id.parse::<u32>().ok());
                let pick = |name: &str| at(name).map(|id| id as usize);
                let font = pick("fontId").and_then(|id| fonts.get(id)).cloned();
                let fill = pick("fillId").and_then(|id| fills.get(id)).cloned();
                let mut style = CellStyle {
                    fill: fill.unwrap_or_default(),
                    ..font.unwrap_or_default()
                };
                let general = align(&mut style, kid(xf, "alignment"));
                let id = at("numFmtId").unwrap_or(0);
                let number = known.entry(id).or_insert_with(|| {
                    let code = codes.get(&id).copied();
                    let code = code.or_else(|| numfmt::builtin(id, chinese))?;
                    NumFmt::parse(code).map(std::rc::Rc::new)
                });
                Format {
                    style,
                    general,
                    number: number.clone(),
                }
            })
            .collect();
        Styles { formats }
    }

    /// 第 `at` 个样式把数写成什么；「常规」的、套不上的是 None。
    pub fn number(&self, at: usize, value: f64, late: bool) -> Option<Shown> {
        self.formats.get(at)?.number.as_ref()?.number(value, late)
    }

    pub fn text(&self, at: usize, text: &str) -> Option<Shown> {
        self.formats.get(at)?.number.as_ref()?.text(text)
    }
}

/// 对齐写进 `style`；返回横着的写没写。
fn align(style: &mut CellStyle, node: Option<Node>) -> bool {
    let value = |name: &str| node.as_ref().and_then(|node| attr(node, name));
    style.align = match value("horizontal") {
        Some("right") => Some(Align::Right),
        Some("center" | "centerContinuous" | "distributed") => Some(Align::Center),
        _ => None,
    };
    style.valign = match value("vertical") {
        Some("top") => Some(Valign::Top),
        Some("center" | "justify" | "distributed") => Some(Valign::Middle),
        _ => None,
    };
    style.wrap = matches!(value("wrapText"), Some("1" | "true"));
    let indent = value("indent").and_then(|indent| indent.parse::<u8>().ok());
    style.indent = indent.unwrap_or(0).min(50);
    matches!(value("horizontal"), None | Some("general"))
}

fn fill_of(fill: Node, colors: &Colors) -> Option<String> {
    if let Some(pattern) = kid(fill, "patternFill") {
        return match attr(&pattern, "patternType") {
            Some("solid") => colors.of(&kid(pattern, "fgColor")?),
            // 网纹的：垫在下面的颜色
            None | Some("none") => None,
            Some(_) => colors.of(&kid(pattern, "bgColor")?),
        };
    }
    // 渐变：取第一种
    let stop = kids(kid(fill, "gradientFill")?, "stop").next()?;
    colors.of(&kid(stop, "color")?)
}

/// 颜色怎么换成 `#rrggbb`。
struct Colors {
    /// 主题里的十二种，照 `theme="…"` 的先后
    theme: Vec<String>,
    /// 文件自己的颜色表
    own: Vec<String>,
}

impl Colors {
    fn parse(root: Node, theme: &str) -> Colors {
        let own = (all(root, "indexedColors").next())
            .map(|list| {
                kids(list, "rgbColor")
                    .map(|one| attr(&one, "rgb").and_then(hex).unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default();
        let theme = parse(theme).map_or(Vec::new(), |doc| {
            let Some(scheme) = all(doc.root(), "clrScheme").next() else {
                return Vec::new();
            };
            let color = |name: &'static str| {
                let node = kid(scheme, name)?;
                let color = kid(node, "srgbClr")
                    .and_then(|color| attr(&color, "val"))
                    .or_else(|| kid(node, "sysClr").and_then(|color| attr(&color, "lastClr")))?;
                hex(color)
            };
            // 编号里浅色在前，和文件里的先后不一样
            [
                "lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5",
                "accent6", "hlink", "folHlink",
            ]
            .into_iter()
            .map(|name| color(name).unwrap_or_default())
            .collect()
        });
        Colors { theme, own }
    }

    /// 底色这样一定要有的。
    fn of(&self, node: &Node) -> Option<String> {
        let number = |name: &str| attr(node, name).and_then(|id| id.parse::<usize>().ok());
        let base = if let Some(rgb) = attr(node, "rgb") {
            hex(rgb)?
        } else if let Some(at) = number("theme") {
            let known = self.theme.get(at).filter(|color| !color.is_empty());
            match (known, at) {
                (Some(color), _) => color.clone(),
                (None, 0) => "ffffff".to_string(),
                (None, 1) => "000000".to_string(),
                _ => return None,
            }
        } else {
            let at = number("indexed")?;
            let own = self.own.get(at).filter(|color| !color.is_empty()).cloned();
            match own.or_else(|| PALETTE.get(at).map(|color| color.to_string())) {
                Some(color) => color,
                // 65 是窗口的底色，64 是字色
                None if at == 65 => "ffffff".to_string(),
                None => return None,
            }
        };
        let tint = attr(node, "tint").and_then(|tint| tint.parse::<f64>().ok());
        Some(format!("#{}", tinted(&base, tint.unwrap_or(0.0))))
    }

    /// 字色；默认的黑字是 None。
    fn text(&self, node: &Node) -> Option<String> {
        let plain = attr(node, "tint").is_none() && attr(node, "theme") == Some("1");
        let color = self.of(node).filter(|_| !plain)?;
        (color != "#000000").then_some(color)
    }
}

/// `FFRRGGBB`、`RRGGBB` → `rrggbb`。
fn hex(color: &str) -> Option<String> {
    let color = color.get(color.len().checked_sub(6)?..)?;
    (color.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| color.to_ascii_lowercase())
}

/// 调亮（正的）、调暗（负的）：只动亮度。
fn tinted(color: &str, tint: f64) -> String {
    let part = |at: usize| {
        let value = u8::from_str_radix(&color[at..at + 2], 16).unwrap_or(0);
        f64::from(value) / 255.0
    };
    if tint == 0.0 || !tint.is_finite() {
        return color.to_string();
    }
    let tint = tint.clamp(-1.0, 1.0);
    let rgb = [part(0), part(2), part(4)];
    let (top, low) = (
        rgb.iter().copied().fold(0.0, f64::max),
        rgb.iter().copied().fold(1.0, f64::min),
    );
    let light = (top + low) / 2.0;
    let want = match tint < 0.0 {
        true => light * (1.0 + tint),
        false => light * (1.0 - tint) + tint,
    };
    // 色相、饱和度不变：各个分量离亮度的远近照新的幅度缩放
    let spread = |light: f64| 1.0 - (2.0 * light - 1.0).abs();
    let scale = match spread(light) {
        0.0 => 0.0,
        old => spread(want) / old,
    };
    let mixed = rgb.map(|value| {
        ((want + (value - light) * scale) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8
    });
    format!("{:02x}{:02x}{:02x}", mixed[0], mixed[1], mixed[2])
}

/// 一格一格攒起来的一张表。
pub struct Build<'a> {
    styles: &'a Styles,
    look: Look,
    known: HashMap<CellStyle, u16>,
}

impl<'a> Build<'a> {
    pub fn new(styles: &'a Styles) -> Build<'a> {
        Build {
            styles,
            look: Look::default(),
            known: HashMap::new(),
        }
    }

    /// 记下第 `row` 行、第 `col` 列的样式和显示的字，返回占多少字节。`format`：格子的 `s`。
    pub fn cell(
        &mut self,
        (row, col): (usize, usize),
        format: usize,
        kind: Kind,
        shown: Option<Shown>,
        raw: &str,
    ) -> usize {
        let base = self.styles.formats.get(format);
        let mut style = base.map(|base| base.style.clone()).unwrap_or_default();
        if base.is_none_or(|base| base.general) {
            style.align = match kind {
                Kind::Text => None,
                Kind::Number | Kind::Date => Some(Align::Right),
                Kind::Flag => Some(Align::Center),
            };
        }
        style.number = kind == Kind::Number;
        let mut used = 0;
        if let Some(shown) = shown {
            if !shown.color.is_empty() {
                style.color = shown.color;
            }
            if shown.text != raw {
                // 空着的写成 `null,`
                used += shown.text.len() + 3;
                used += put(&mut self.look.shown, (row, col), Some(shown.text)) * 5;
            }
        }
        let at = match self.known.get(&style) {
            Some(at) => *at,
            None if style == CellStyle::default() || self.known.len() >= STYLES_MAX => 0,
            None => {
                self.look.styles.push(style.clone());
                let at = self.look.styles.len() as u16;
                self.known.insert(style, at);
                at
            }
        };
        if at > 0 {
            used += put(&mut self.look.cells, (row, col), at) * 2;
        }
        used
    }

    /// 工作表（`worksheet` 那个节点）里别的几样，和 `sheet` 的字对上。
    pub fn finish(mut self, root: Node, sheet: &Sheet, hidden: bool) -> Option<Box<Look>> {
        let look = &mut self.look;
        let (rows, cols) = merges(root, sheet, &mut look.merges);
        look.cells.truncate(rows);
        look.shown.truncate(rows);
        for row in &mut look.cells {
            row.truncate(cols);
            trim(row);
        }
        for row in &mut look.shown {
            row.truncate(cols);
            trim(row);
        }
        trim(&mut look.cells);
        trim(&mut look.shown);
        sizes(root, (rows, cols), look);
        let pane = (kid(root, "sheetViews").and_then(|views| kid(views, "sheetView")))
            .and_then(|view| kid(view, "pane"))
            .filter(|pane| matches!(attr(pane, "state"), Some("frozen" | "frozenSplit")));
        if let Some(pane) = pane {
            let split = |name: &str, most: usize| {
                let value = attr(&pane, name).and_then(|split| split.parse::<f64>().ok());
                (value.unwrap_or(0.0).max(0.0) as usize).min(most) as u32
            };
            (look.freeze_rows, look.freeze_cols) = (split("ySplit", rows), split("xSplit", cols));
        }
        look.hidden = hidden;
        (!self.look.is_empty()).then(|| Box::new(self.look))
    }
}

/// 放进第 `row` 行、第 `col` 列，前面没有的补上；返回这一行长了几格。
fn put<T: Default + Clone>(grid: &mut Vec<Vec<T>>, (row, col): (usize, usize), value: T) -> usize {
    if grid.len() <= row {
        grid.resize(row + 1, Vec::new());
    }
    let line = &mut grid[row];
    let added = (col + 1).saturating_sub(line.len());
    if added > 0 {
        line.resize(col + 1, T::default());
    }
    line[col] = value;
    added
}

/// 末尾没有的去掉。
fn trim<T: Default + PartialEq>(list: &mut Vec<T>) {
    while list.last().is_some_and(|last| *last == T::default()) {
        list.pop();
    }
}

/// 合并的格子；返回一共几行几列：有字的，加上从里面伸出去的。
fn merges(root: Node, sheet: &Sheet, out: &mut Vec<Merge>) -> (usize, usize) {
    let (rows, cols) = (sheet.rows.len(), sheet.width());
    let mut size = (rows, cols);
    let list = kid(root, "mergeCells");
    for one in (list.into_iter())
        .flat_map(|list| kids(list, "mergeCell"))
        .take(MERGES_MAX)
    {
        let Some((from, to)) = attr(&one, "ref").and_then(|text| text.split_once(':')) else {
            continue;
        };
        let (Some((top, left)), Some((bottom, right))) = (place(from), place(to)) else {
            continue;
        };
        if top >= rows || left >= cols || bottom < top || right < left {
            continue;
        }
        let end = |end: usize, last: usize, reach: usize| match end + 1 > last + reach {
            true => last,
            false => end + 1,
        };
        let (bottom, right) = (end(bottom, rows, REACH.1), end(right, cols, REACH.0));
        size = (size.0.max(bottom), size.1.max(right));
        out.push(Merge {
            row: top as u32,
            col: left as u32,
            rows: (bottom - top) as u32,
            cols: (right - left) as u32,
        });
    }
    out.retain(|one| one.rows > 1 || one.cols > 1);
    size
}

/// `B3` → 第几行、第几列（从 0 起）。
fn place(text: &str) -> Option<(usize, usize)> {
    let text = text.replace('$', "");
    let digits = text.trim_start_matches(|ch: char| ch.is_ascii_alphabetic());
    let row = digits.parse::<usize>().ok()?.checked_sub(1)?;
    Some((row, crate::xlsx::column(&text)?))
}

/// 列宽、行高、隐藏的。
fn sizes(root: Node, (rows, cols): (usize, usize), look: &mut Look) {
    let number = |node: &Node, name: &str| {
        let value = attr(node, name).and_then(|value| value.parse::<f64>().ok());
        value.filter(|value| (0.0..=10_000.0).contains(value))
    };
    let on = |node: &Node, name: &str| matches!(attr(node, name), Some("1" | "true"));
    let format = kid(root, "sheetFormatPr");
    // 列宽写的是几个数字宽，一个 7 像素；行高写的是磅
    let wide = |chars: f64| (chars * 7.0).round() as u16;
    let high = |points: f64| (points * 4.0 / 3.0).round() as u16;
    let usual = (format.as_ref()).and_then(|format| number(format, "defaultColWidth"));
    look.widths = vec![usual.map_or(0, wide); cols];
    let mut hidden = vec![false; cols];
    let list = kids(root, "cols").flat_map(|list| kids(list, "col"));
    for col in list.take(16_384) {
        let at = |name: &str| attr(&col, name).and_then(|at| at.parse::<usize>().ok());
        let (Some(from), Some(to)) = (at("min"), at("max")) else {
            continue;
        };
        for at in from.max(1)..=to.min(cols) {
            if let Some(chars) = number(&col, "width") {
                look.widths[at - 1] = wide(chars);
            }
            hidden[at - 1] |= on(&col, "hidden");
        }
    }
    let hidden = hidden.iter().enumerate().filter(|(_, hidden)| **hidden);
    look.hidden_cols = hidden.map(|(at, _)| at as u32).collect();
    trim(&mut look.widths);

    let written = (format.as_ref()).and_then(|format| number(format, "defaultRowHeight"));
    let custom = format.is_some_and(|format| on(&format, "customHeight"));
    let usual = written.unwrap_or(ROW_HEIGHT);
    look.heights = vec![if custom { high(usual) } else { 0 }; rows];
    let data = kids(root, "sheetData").flat_map(|data| kids(data, "row"));
    for (index, row) in data.enumerate() {
        let at = attr(&row, "r")
            .and_then(|at| at.parse::<usize>().ok())
            .map_or(index, |at| at.saturating_sub(1));
        if at >= rows {
            continue;
        }
        if let Some(points) = number(&row, "ht") {
            let same = (points - usual).abs() < 0.5 && !custom;
            look.heights[at] = if same { 0 } else { high(points) };
        }
        if on(&row, "hidden") {
            look.hidden_rows.push(at as u32);
        }
    }
    look.hidden_rows.sort_unstable();
    look.hidden_rows.dedup();
    trim(&mut look.heights);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 颜色_主题_调亮调暗_编号() {
        assert_eq!(hex("FF6648D4").as_deref(), Some("6648d4"));
        assert_eq!(hex("xyz"), None);
        assert_eq!(hex("é48d4x"), None);
        // Excel 给的：强调色 1 淡 80%、深 25%
        assert_eq!(tinted("4472c4", 0.8), "dae3f3");
        assert_eq!(tinted("4472c4", -0.25), "2f5597");
        assert_eq!(tinted("ffffff", -0.15), "d9d9d9");
        assert_eq!(tinted("000000", 0.5), "808080");
        assert_eq!(tinted("4472c4", f64::NAN), "4472c4");
        assert_eq!(place("$B$3"), Some((2, 1)));
        assert_eq!((place("A0"), place("3"), place("")), (None, None, None));
    }

    const THEME: &str = r#"<a:theme xmlns:a="a"><a:themeElements><a:clrScheme name="x">
        <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
        <a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2>
        <a:accent1><a:srgbClr val="4472C4"/></a:accent1></a:clrScheme></a:themeElements></a:theme>"#;

    const STYLES: &str = r##"<styleSheet>
        <numFmts><numFmt numFmtId="176" formatCode="&quot;¥&quot;#,##0.00;[Red]\-&quot;¥&quot;#,##0.00"/>
            <numFmt numFmtId="177" formatCode="&quot;编号 &quot;@"/></numFmts>
        <fonts><font><sz val="11"/><color theme="1"/></font>
            <font><b/><sz val="11"/><color rgb="FFFFFFFF"/></font>
            <font><i/><u/><strike val="0"/><sz val="22"/><color rgb="FF000000"/></font></fonts>
        <fills><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>
            <fill><patternFill patternType="solid"><fgColor theme="4" tint="0.8"/><bgColor indexed="64"/></patternFill></fill>
            <fill><gradientFill><stop position="0"><color rgb="FF6648D4"/></stop></gradientFill></fill></fills>
        <cellXfs><xf numFmtId="0" fontId="0" fillId="0"/>
            <xf numFmtId="0" fontId="1" fillId="3"><alignment horizontal="center" vertical="center" wrapText="1"/></xf>
            <xf numFmtId="176" fontId="0" fillId="0"/><xf numFmtId="10" fontId="0" fillId="2"/>
            <xf numFmtId="14" fontId="2" fillId="0"><alignment horizontal="left" indent="2" vertical="top"/></xf>
            <xf numFmtId="177" fontId="0" fillId="0"/></cellXfs>
        <dxfs><dxf><font><color rgb="FFFF0000"/></font><fill><patternFill><bgColor rgb="FF00FF00"/></patternFill></fill></dxf></dxfs>
        </styleSheet>"##;

    const SHEET: &str = r#"<worksheet><sheetViews><sheetView><pane xSplit="1" ySplit="2" state="frozen"/></sheetView></sheetViews>
        <sheetFormatPr defaultRowHeight="15"/>
        <cols><col min="1" max="1" width="20.7109375" customWidth="1"/><col min="3" max="16384" width="9" hidden="1"/></cols>
        <sheetData>
        <row r="1" ht="30" customHeight="1"><c r="A1" s="1" t="inlineStr"><is><t>预算</t></is></c><c r="B1" s="1"/><c r="C1" s="1"/></row>
        <row r="2" ht="15.2"><c r="A2" s="5" t="inlineStr"><is><t>7</t></is></c><c r="B2" s="2"><v>1280000</v></c><c r="C2" s="3"><v>0.8604300781</v></c></row>
        <row r="3" hidden="1"><c r="A3" s="4"><v>46082</v></c><c r="B3" s="2"><v>-5</v></c><c r="C3" t="b"><v>1</v></c></row>
        <row r="4"><c r="A4"><v>3</v></c><c r="B4" t="e"><v>#N/A</v></c></row>
        <row r="9"><c r="A9" s="1"/></row></sheetData>
        <mergeCells><mergeCell ref="A1:C1"/><mergeCell ref="A4:A6"/><mergeCell ref="B4:XFD4"/><mergeCell ref="H9:I9"/><mergeCell ref="坏"/></mergeCells></worksheet>"#;

    fn book(sheet: &str, look: bool) -> fr_core::preview::Preview {
        let path = crate::pack::tests::pack(
            "look.xlsx",
            &[
                (
                    "xl/workbook.xml",
                    r#"<workbook xmlns:r="r"><sheets><sheet name="汇总" state="hidden" r:id="rId1"/></sheets></workbook>"#,
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
                    <Relationship Id="rId2" Target="theme/theme1.xml"/></Relationships>"#,
                ),
                ("xl/theme/theme1.xml", THEME),
                ("xl/styles.xml", STYLES),
                ("xl/worksheets/sheet1.xml", sheet),
            ],
        );
        let want = crate::Want {
            limit: 1 << 20,
            html: None,
            look,
            chinese: true,
        };
        let done = crate::convert_as(&path, &want).unwrap();
        let _ = std::fs::remove_file(&path);
        done
    }

    #[test]
    fn 表格在文件里的样子() {
        let preview = book(SHEET, true);
        let sheet = &preview.sheets[0];
        // 原来的字不变
        assert_eq!(sheet.rows[1], ["7", "1280000", "0.8604300781"]);
        assert_eq!(sheet.rows[2], ["2026-03-01", "-5", "TRUE"]);
        assert_eq!(sheet.size(), (6, 3));
        let look = sheet.look.as_ref().unwrap();
        // 套好格式的字
        assert_eq!(
            (
                sheet.text(0, 0),
                sheet.text(1, 0),
                sheet.text(1, 1),
                sheet.text(1, 2)
            ),
            ("预算", "编号 7", "¥1,280,000.00", "86.04%")
        );
        assert_eq!(
            (sheet.text(2, 0), sheet.text(2, 1), sheet.text(3, 0)),
            ("2026/3/1", "-¥5.00", "3")
        );
        assert_eq!(look.shown[3..].len(), 0);
        // 样式
        let head = sheet.style(0, 2).unwrap();
        assert_eq!(
            (
                head.fill.as_str(),
                head.color.as_str(),
                head.bold,
                head.wrap,
                head.align,
                head.valign
            ),
            (
                "#6648d4",
                "#ffffff",
                true,
                true,
                Some(Align::Center),
                Some(Valign::Middle)
            )
        );
        let money = sheet.style(1, 1).unwrap();
        assert!(money.number && money.align == Some(Align::Right) && money.color.is_empty());
        assert_eq!(sheet.style(2, 1).unwrap().color, "#ff0000");
        assert_eq!(sheet.style(1, 2).unwrap().fill, "#dae3f3");
        let date = sheet.style(2, 0).unwrap();
        assert_eq!(
            (
                date.number,
                date.align,
                date.valign,
                date.indent,
                date.size,
                date.color.as_str()
            ),
            (false, None, Some(Valign::Top), 2, 200, "")
        );
        assert!(date.italic && date.underline && !date.strike && !date.bold);
        assert_eq!(sheet.style(2, 2).unwrap().align, Some(Align::Center));
        // 写成文字的数字不算数
        assert_eq!(sheet.style(1, 0), None);
        // 一样的只存一份
        assert_eq!(
            (look.cells[0][0], look.cells[0][1]),
            (look.cells[0][2], look.cells[0][2])
        );
        // 合并的伸到有字的外面；整行合并的截到有字的列；不在有字的地方起头的不要
        let merges: Vec<_> = look
            .merges
            .iter()
            .map(|one| (one.row, one.col, one.rows, one.cols))
            .collect();
        assert_eq!(merges, [(0, 0, 1, 3), (3, 0, 3, 1), (3, 1, 1, 2)]);
        assert_eq!(
            (look.widths.as_slice(), look.heights.as_slice()),
            (&[145, 0, 63][..], &[40][..])
        );
        assert_eq!(
            (look.hidden_rows.as_slice(), look.hidden_cols.as_slice()),
            (&[2][..], &[2][..])
        );
        assert_eq!(
            (look.freeze_rows, look.freeze_cols, look.hidden),
            (2, 1, true)
        );
    }

    #[test]
    fn 没说画得了的和以前一样() {
        let (old, new) = (book(SHEET, false), book(SHEET, true));
        assert!(old.sheets[0].look.is_none() && old.plain && !new.plain);
        assert_eq!(old.sheets[0].rows, new.sheets[0].rows);
        assert!(!serde_json::to_string(&old).unwrap().contains("look"));
        // 有图、图表的照旧写明只带了文字和表格
        let drawn = SHEET.replace("</worksheet>", r#"<drawing id="rId1"/></worksheet>"#);
        assert!(book(&drawn, true).plain);
    }

    #[test]
    fn 写坏的样子不出错() {
        for sheet in [
            r#"<worksheet><cols><col min="0" max="99999999999" width="nan"/><col/></cols><sheetFormatPr defaultColWidth="1e9" customHeight="1" defaultRowHeight="-3"/>
                <sheetData><row r="0" ht="1e30" hidden="1"><c r="A1" s="999"><v>1e400</v></c></row><row><c r="ZZZZ9"><v>1</v></c></row></sheetData>
                <mergeCells><mergeCell/><mergeCell ref="C3:A1"/><mergeCell ref="A1:A99999999999999999999"/></mergeCells></worksheet>"#,
            r#"<worksheet><sheetViews/><sheetData/></worksheet>"#,
            "<worksheet/>",
        ] {
            let _ = book(sheet, true);
        }
        let row = |at: usize| {
            let cells: String = (0..200).map(|_| r#"<c s="2"><v>1234.5</v></c>"#).collect();
            format!(r#"<row r="{at}">{cells}</row>"#)
        };
        let rows: String = (1..=2000).map(row).collect();
        // 样子也算进大小：截在上限里
        let preview = book(
            &format!("<worksheet><sheetData>{rows}</sheetData></worksheet>"),
            true,
        );
        let size = serde_json::to_string(&preview).unwrap().len();
        assert!(preview.cut && size < 3 << 20, "{size}");
        // 一段列写了几万遍的
        let col = r#"<col min="1" max="16384" hidden="1"/>"#.repeat(50_000);
        let row = r#"<row><c r="GR1"><v>1</v></c></row>"#;
        let sheet =
            format!("<worksheet><cols>{col}</cols><sheetData>{row}</sheetData></worksheet>");
        let look = book(&sheet, true).sheets.remove(0).look.unwrap();
        assert_eq!(look.hidden_cols.len(), 200);
    }
}
