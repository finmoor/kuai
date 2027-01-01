//! `.xlsx`、`.xlsm` → 表格：每张表一行行的格子。公式给算好的值；日期照格式认出来写成日期，别的数给原来的值。
//! 合并的格子只有左上角那格有字（文件里就是这样存的）。
//!
//! 客户端画得了的（[`Want::look`]）另带在文件里的样子（[`crate::look`]）：套好数字格式的字、样式、合并、列宽行高、
//! 隐藏和冻结。图表不管。

use fr_core::preview::{Format, Preview, Sheet};
use roxmltree::Node;

use crate::Want;
use crate::look::{self, Build, Styles};
use crate::pack::{Fallible, Pack, all, attr, kid, kids, parse, rels};

/// 一张表最多给这么多行、这么多列
const ROWS: usize = 2000;
const COLS: usize = 200;

pub fn convert(pack: &mut Pack, want: &Want) -> Fallible<Preview> {
    let workbook = pack.must("xl/workbook.xml")?;
    let links = (pack.read("xl/_rels/workbook.xml.rels")?)
        .map(|text| rels(&text, "xl"))
        .unwrap_or_default();
    let strings = match pack.read("xl/sharedStrings.xml")? {
        Some(text) => shared(&text)?,
        None => Vec::new(),
    };
    let styles = pack.read("xl/styles.xml")?.unwrap_or_default();
    let dates = date_styles(&styles);
    let looks = match want.look {
        true => {
            let theme = links.iter().find(|(_, path)| path.contains("/theme/"));
            let theme = theme.map_or("xl/theme/theme1.xml", |(_, path)| path);
            let theme = pack.read(theme)?.unwrap_or_default();
            Some(Styles::parse(&styles, &theme, want.chinese))
        }
        false => None,
    };
    let doc = parse(&workbook)?;
    // 1904 年起算的（旧版 Mac 的 Excel）
    let late = all(doc.root(), "workbookPr")
        .next()
        .and_then(|props| attr(&props, "date1904"))
        .is_some_and(|value| value == "1" || value == "true");
    let (mut sheets, mut used, mut full, mut more_sheets) = (Vec::new(), 0usize, false, 0u32);
    // 有图、有图表
    let mut drawn = false;
    for sheet in all(doc.root(), "sheet") {
        let name = attr(&sheet, "name").unwrap_or_default().to_string();
        let path = attr(&sheet, "id")
            .and_then(|id| links.iter().find(|(link, _)| link == id))
            .map(|(_, path)| path.clone());
        // 图表占一整张的（`chartsheets/`）、宏表没有格子
        let Some(path) = path.filter(|path| path.contains("worksheets/")) else {
            drawn = true;
            continue;
        };
        // 前面的已经到了上限
        if full {
            more_sheets += 1;
            continue;
        }
        let Some(text) = pack.read(&path)? else {
            continue;
        };
        drawn |= text.contains("<drawing ") || text.contains(":drawing ");
        let book = Book {
            strings: &strings,
            dates: &dates,
            late,
            looks: looks.as_ref(),
            hidden: matches!(attr(&sheet, "state"), Some("hidden" | "veryHidden")),
        };
        let (sheet, took, over) = rows_of(&text, name, &book, want.limit.saturating_sub(used))?;
        used += took;
        full = over;
        sheets.push(sheet);
    }
    let cut = more_sheets > 0
        || (sheets.iter()).any(|sheet: &Sheet| sheet.more > 0 || sheet.more_cols > 0);
    Ok(Preview {
        format: Format::Sheets,
        sheets,
        cut,
        more_sheets,
        // 图、图表没带
        plain: !want.look || drawn,
        ..Preview::default()
    })
}

struct Book<'a> {
    strings: &'a [String],
    /// 各个格子样式是不是日期、时长（格子的 `s` 是第几个）
    dates: &'a [Kind],
    late: bool,
    /// 要带样子的才有
    looks: Option<&'a Styles>,
    /// 这张工作表是隐藏的
    hidden: bool,
}

/// 格子里的数照格式是什么。
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Number,
    Date,
    /// 过了多久（`[h]:mm`）：小时数不到天就进位
    Elapsed,
}

/// 共用的字符串表：一项里几段不同字体的连起来，注音不算。
fn shared(text: &str) -> Fallible<Vec<String>> {
    let doc = parse(text)?;
    Ok(all(doc.root(), "si").map(rich).collect())
}

/// 一项字符串里的字（`t` 直接在下面，或在各个 `r` 里）。
fn rich(node: Node) -> String {
    let mut out = String::new();
    for child in node.children() {
        match child.tag_name().name() {
            "t" => out.push_str(child.text().unwrap_or_default()),
            "r" => {
                for part in kids(child, "t") {
                    out.push_str(part.text().unwrap_or_default());
                }
            }
            _ => {}
        }
    }
    unescape(out)
}

/// Excel 把控制字符写成 `_x000D_` 这样：换回来（回车不要，换行另有一个）。
fn unescape(text: String) -> String {
    if !text.contains("_x") {
        return text;
    }
    let (mut out, mut rest) = (String::with_capacity(text.len()), text.as_str());
    while let Some(at) = rest.find("_x") {
        out.push_str(&rest[..at]);
        let code = (rest.get(at + 2..at + 6))
            .filter(|_| rest.as_bytes().get(at + 6) == Some(&b'_'))
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .and_then(char::from_u32);
        match code {
            Some(ch) => {
                if ch != '\r' {
                    out.push(ch);
                }
                rest = &rest[at + 7..];
            }
            None => {
                out.push_str("_x");
                rest = &rest[at + 2..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// 样式表里各个格子样式是不是日期：内置的日期格式编号，或者自定义格式里写着年月日时分。
fn date_styles(text: &str) -> Vec<Kind> {
    let Ok(doc) = parse(text) else {
        return Vec::new();
    };
    let custom: Vec<(u32, Kind)> = all(doc.root(), "numFmt")
        .filter_map(|format| {
            let id = attr(&format, "numFmtId")?.parse().ok()?;
            Some((id, kind_of(attr(&format, "formatCode")?)))
        })
        .collect();
    let Some(formats) = all(doc.root(), "cellXfs").next() else {
        return Vec::new();
    };
    kids(formats, "xf")
        .map(|format| {
            let id: u32 = attr(&format, "numFmtId")
                .and_then(|id| id.parse().ok())
                .unwrap_or(0);
            match custom.iter().find(|(known, _)| *known == id) {
                Some((_, kind)) => *kind,
                None if id == 46 => Kind::Elapsed,
                None if matches!(id, 14..=22 | 27..=36 | 45..=47 | 50..=58) => Kind::Date,
                None => Kind::Number,
            }
        })
        .collect()
}

/// 格式码写的是不是日期、时间：去掉引号里的字、方括号里的（颜色、区域）、照写的一个字（`\\` 后面的，
/// 占位的 `_`、`*` 后面的）以后还有 y、m、d、h、s。
fn kind_of(code: &str) -> Kind {
    // 方括号里是时、分、秒的是时长
    let lower = code.to_lowercase();
    if ["[h]", "[hh]", "[m]", "[mm]", "[s]", "[ss]"]
        .iter()
        .any(|mark| lower.contains(mark))
    {
        return Kind::Elapsed;
    }
    let (mut quoted, mut bracket) = (false, false);
    let mut chars = lower.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '[' => bracket = true,
            ']' => bracket = false,
            '\\' | '_' | '*' => {
                chars.next();
            }
            'y' | 'm' | 'd' | 'h' | 's' if !bracket => return Kind::Date,
            _ => {}
        }
    }
    Kind::Number
}

/// 一张表；占了多少字节；是不是因为超了字节数停的。
fn rows_of(text: &str, name: String, book: &Book, limit: usize) -> Fallible<(Sheet, usize, bool)> {
    let doc = parse(text)?;
    let mut sheet = Sheet {
        name,
        ..Sheet::default()
    };
    let Some(data) = all(doc.root(), "sheetData").next() else {
        return Ok((sheet, 0, false));
    };
    let mut build = book.looks.map(Build::new);
    let (mut rows, mut used, mut over) = (Vec::<Vec<String>>::new(), 0usize, false);
    // 有字的最后一行、最右一列（都从 1 起）：只设了格式的空行空列不算没给
    let (mut last_row, mut last_col) = (0usize, 0usize);
    for (index, row) in kids(data, "row").enumerate() {
        // 行号写着的照它（中间空着的行补上），没写的接着排
        let at = attr(&row, "r")
            .and_then(|number| number.parse::<usize>().ok())
            .map_or(index, |number| number.saturating_sub(1));
        if over || at >= ROWS {
            if kids(row, "c").any(|cell| !value_of(cell, book).is_empty()) {
                last_row = last_row.max(at + 1);
            }
            continue;
        }
        let mut cells: Vec<String> = Vec::new();
        let mut took = 0;
        for (order, cell) in kids(row, "c").enumerate() {
            let col = attr(&cell, "r").and_then(column).unwrap_or(order);
            let value = value_of(cell, book);
            if let Some(build) = build.as_mut().filter(|_| col < COLS) {
                took += styled(build, book, cell, (at, col), &value);
            }
            if value.is_empty() {
                continue;
            }
            last_col = last_col.max(col + 1);
            if col >= COLS {
                continue;
            }
            if cells.len() <= col {
                cells.resize(col + 1, String::new());
            }
            cells[col] = value;
        }
        took += cells.iter().map(|cell| cell.len() + 1).sum::<usize>();
        // 只有格式的行不算：末尾的都不给
        if !cells.is_empty() {
            used += took;
        }
        if used > limit {
            used -= took;
            over = true;
            last_row = last_row.max(at + 1);
            continue;
        }
        if rows.len() < at {
            rows.resize(at, Vec::new());
        }
        rows.push(cells);
    }
    // 末尾的空行不要
    while rows.last().is_some_and(Vec::is_empty) {
        rows.pop();
    }
    // 照最后有字的那行算，中间空着的也在内
    sheet.more = last_row.saturating_sub(rows.len()) as u32;
    sheet.more_cols = last_col.saturating_sub(COLS) as u32;
    sheet.rows = rows;
    sheet.head = sheet.looks_headed();
    if let Some(build) = build {
        sheet.look = build.finish(doc.root_element(), &sheet, book.hidden);
    }
    Ok((sheet, used, over))
}

/// 一格的样式、套好数字格式的字，返回占多少字节。`value`：没有套的。
fn styled(build: &mut Build, book: &Book, cell: Node, at: (usize, usize), value: &str) -> usize {
    let format = attr(&cell, "s").and_then(|style| style.parse::<usize>().ok());
    let format = format.unwrap_or(0);
    let raw = kid(cell, "v").and_then(|value| value.text());
    let number = raw.and_then(|raw| raw.trim().parse::<f64>().ok());
    let looks = book.looks.filter(|_| !value.is_empty());
    let (kind, shown) = match attr(&cell, "t") {
        _ if value.is_empty() => (look::Kind::Text, None),
        Some("b" | "e") => (look::Kind::Flag, None),
        Some("d") => (look::Kind::Date, None),
        None | Some("n") if number.is_some() => {
            let kind = match book.dates.get(format) {
                Some(Kind::Date | Kind::Elapsed) => look::Kind::Date,
                _ => look::Kind::Number,
            };
            let number = number.unwrap_or(0.0);
            (
                kind,
                looks.and_then(|looks| looks.number(format, number, book.late)),
            )
        }
        _ => (
            look::Kind::Text,
            looks.and_then(|looks| looks.text(format, value)),
        ),
    };
    build.cell(at, format, kind, shown, value)
}

/// 格子的位置（`B3`）里是第几列（从 0 起）。
pub fn column(reference: &str) -> Option<usize> {
    let letters: Vec<u8> = (reference.bytes())
        .take_while(u8::is_ascii_alphabetic)
        .collect();
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let number = letters.iter().fold(0usize, |sum, letter| {
        sum * 26 + (letter.to_ascii_uppercase() - b'A') as usize + 1
    });
    Some(number - 1)
}

/// 一个格子显示的字。
fn value_of(cell: Node, book: &Book) -> String {
    let raw = kid(cell, "v")
        .and_then(|value| value.text())
        .unwrap_or_default();
    // 没存算出来的值的公式（不是 Excel 写的文件）：写公式本身
    if raw.is_empty()
        && let Some(formula) = kid(cell, "f").and_then(|formula| formula.text())
    {
        return format!("={formula}");
    }
    match attr(&cell, "t") {
        Some("s") => (raw.trim().parse::<usize>().ok())
            .and_then(|index| book.strings.get(index))
            .cloned()
            .unwrap_or_default(),
        Some("inlineStr") => kid(cell, "is").map(rich).unwrap_or_default(),
        Some("b") => match raw.trim() {
            "1" => "TRUE".to_string(),
            _ => "FALSE".to_string(),
        },
        Some("str") => unescape(raw.to_string()),
        Some("e" | "d") => raw.to_string(),
        _ => {
            let Ok(number) = raw.trim().parse::<f64>() else {
                return raw.to_string();
            };
            let date = attr(&cell, "s")
                .and_then(|style| style.parse::<usize>().ok())
                .and_then(|style| book.dates.get(style))
                .copied()
                .unwrap_or(Kind::Number);
            match date {
                Kind::Date => date_text(number, book.late),
                Kind::Elapsed => elapsed_text(number),
                Kind::Number => number_text(number),
            }
        }
    }
}

/// 数：整数照写；小数去掉二进制带来的尾巴（`0.30000000000000004`）；很小、写成小数会少了几位的用科学记数，
/// 样子同 Excel（`1.2E-11`）。
pub fn number_text(number: f64) -> String {
    if number == 0.0 {
        return "0".to_string();
    }
    if number.fract() == 0.0 && number.abs() < 1e15 {
        return format!("{number:.0}");
    }
    fn trimmed(text: &str) -> &str {
        text.trim_end_matches('0').trim_end_matches('.')
    }
    let plain = format!("{number:.10}");
    let plain = trimmed(&plain);
    // Excel 存 15 位有效数字
    let exact = format!("{number:.14e}");
    if number.abs() < 1e-4
        && plain.parse::<f64>() != exact.parse::<f64>()
        && let Some((digits, power)) = exact.split_once("e-")
    {
        return format!("{}E-{power:0>2}", trimmed(digits));
    }
    plain.to_string()
}

/// 时长（天数）→ `26:30:00`。
fn elapsed_text(days: f64) -> String {
    let seconds = (days.abs() * 86_400.0).round() as u64;
    let sign = if days < 0.0 { "-" } else { "" };
    format!(
        "{sign}{}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// 日期的序号（1900 年起的天数，小数是一天里的时刻）→ `2026-03-01`、`2026-03-01 09:30:00`、`09:30:00`。
fn date_text(serial: f64, late: bool) -> String {
    if !(0.0..2_958_466.0).contains(&serial) {
        return number_text(serial);
    }
    let seconds = (serial.fract() * 86_400.0).round() as u64;
    let (mut days, seconds) = match seconds >= 86_400 {
        true => (serial.trunc() as i64 + 1, 0),
        false => (serial.trunc() as i64, seconds),
    };
    let clock = format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    // 只有时刻
    if days == 0 {
        return clock;
    }
    if late {
        days += 1462;
    }
    // Excel 把 1900 年当闰年：序号 60 是不存在的 2 月 29 日，之后的都多算了一天
    if days > 60 {
        days -= 1;
    }
    // 序号 1 是 1900-01-01：换成 1970-01-01 起的天数
    let (year, month, day) = civil(days - 25_568);
    match seconds {
        0 => format!("{year:04}-{month:02}-{day:02}"),
        _ => format!("{year:04}-{month:02}-{day:02} {clock}"),
    }
}

/// 1970-01-01 起的天数 → 年月日。
pub fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::tests::pack;

    const WORKBOOK: &str = r#"<workbook xmlns:r="r"><sheets>
        <sheet name="订单" sheetId="1" r:id="rId1"/><sheet name="空表" sheetId="2" r:id="rId2"/></sheets></workbook>"#;
    const RELS: &str = r#"<Relationships>
        <Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
        <Relationship Id="rId2" Target="/xl/worksheets/sheet2.xml"/></Relationships>"#;
    const STRINGS: &str = r#"<sst><si><t>名称</t></si><si><r><t>数</t></r><r><t>量</t></r><rPh><t>注音</t></rPh></si>
        <si><t>日期</t></si><si><t>螺丝</t></si></sst>"#;
    const STYLES: &str = r#"<styleSheet><numFmts><numFmt numFmtId="176" formatCode="yyyy&quot;年&quot;m&quot;月&quot;"/>
        <numFmt numFmtId="177" formatCode="[Red]0.00&quot;d&quot;"/></numFmts>
        <cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="176"/><xf numFmtId="177"/></cellXfs></styleSheet>"#;
    const SHEET: &str = r#"<worksheet><sheetData>
        <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="D1" t="s"><v>2</v></c></row>
        <row r="3"><c r="A3" t="s"><v>3</v></c><c r="B3"><v>0.30000000000000004</v></c><c r="C3" t="b"><v>1</v></c>
            <c r="D3" s="1"><v>46082</v></c><c r="E3" s="2"><v>46082.5</v></c><c r="F3" s="3"><v>2.5</v></c></row>
        <row r="4"><c r="A4" t="inlineStr"><is><t>垫片</t></is></c><c r="B4"><f>SUM(B3)</f><v>12</v></c>
            <c r="C4" t="str"><f>A4</f><v>垫片</v></c></row>
        </sheetData></worksheet>"#;

    fn book() -> std::path::PathBuf {
        pack(
            "a.xlsx",
            &[
                ("xl/workbook.xml", WORKBOOK),
                ("xl/_rels/workbook.xml.rels", RELS),
                ("xl/sharedStrings.xml", STRINGS),
                ("xl/styles.xml", STYLES),
                ("xl/worksheets/sheet1.xml", SHEET),
                (
                    "xl/worksheets/sheet2.xml",
                    "<worksheet><sheetData/></worksheet>",
                ),
            ],
        )
    }

    #[test]
    fn 各张表的格子_字符串_数_日期_公式的值() {
        let path = book();
        let preview = crate::convert(&path, 1 << 20).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(preview.format, Format::Sheets);
        let names: Vec<&str> = preview
            .sheets
            .iter()
            .map(|sheet| sheet.name.as_str())
            .collect();
        assert_eq!(names, ["订单", "空表"]);
        let rows = &preview.sheets[0].rows;
        assert_eq!(rows[0], ["名称", "数量", "", "日期"]);
        // 中间空着的行留着
        assert!(rows[1].is_empty());
        // 日期格式的写成日期；格式码里引号、方括号里的字母不算
        assert_eq!(
            rows[2],
            [
                "螺丝",
                "0.3",
                "TRUE",
                "2026-03-01",
                "2026-03-01 12:00:00",
                "2.5"
            ]
        );
        assert_eq!(rows[3], ["垫片", "12", "垫片"]);
        assert!(preview.sheets[1].rows.is_empty());
        assert!(!preview.cut);
        // 头一行中间空着一格：不像列名
        assert!(!preview.sheets[0].head);
    }

    #[test]
    fn 太多的只给前面的_写明后面还有几行() {
        let path = book();
        let preview = crate::convert(&path, 30).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(preview.sheets.len(), 1);
        assert_eq!(preview.sheets[0].rows.len(), 1);
        // 照第几行算：第 4 行有字，中间空着的第 2 行也在内
        assert_eq!(preview.sheets[0].more, 3);
        assert_eq!(preview.more_sheets, 1);
        assert!(preview.cut);
    }

    #[test]
    fn 右边没给的列_末尾只有格式的行不算() {
        let book = Book {
            strings: &[],
            dates: &[],
            late: false,
            looks: None,
            hidden: false,
        };
        let text = r#"<worksheet><sheetData>
            <row r="1"><c r="A1"><v>1</v></c><c r="GT1"><v>2</v></c><c r="GZ1" s="1"/></row>
            <row r="2001"><c r="A2001" s="1"/></row></sheetData></worksheet>"#;
        let (sheet, _, over) = rows_of(text, String::new(), &book, 1 << 20).unwrap();
        assert!(!over);
        // GT 是第 202 列；GZ 只有格式
        assert_eq!((sheet.rows.len(), sheet.more, sheet.more_cols), (1, 0, 2));
    }

    #[test]
    fn 格式码是日期还是时长() {
        for code in [
            "yyyy/m/d;@",
            "[$-804]aaaa;@d",
            "上午/下午h\"时\"mm\"分\"",
            "m\\-d",
        ] {
            assert_eq!(kind_of(code), Kind::Date, "{code}");
        }
        for code in [
            "G/通用格式",
            "0.00\\d",
            "#,##0_d",
            "\"共\"0\"days\"",
            "[Red]0.00",
        ] {
            assert_eq!(kind_of(code), Kind::Number, "{code}");
        }
        assert_eq!(kind_of("[h]:mm"), Kind::Elapsed);
        assert_eq!(elapsed_text(1.104_166_666_7), "26:30:00");
    }

    #[test]
    fn 很小的数不写成零() {
        for (number, text) in [
            (1.2e-11, "1.2E-11"),
            (-2.5e-12, "-2.5E-12"),
            (1.234_567_89e-7, "1.23456789E-07"),
            (2.5e-7, "0.00000025"),
            (0.1 + 0.2, "0.3"),
            (-0.0, "0"),
            (17.0, "17"),
        ] {
            assert_eq!(number_text(number), text);
        }
    }

    #[test]
    fn 控制字符的写法换回来() {
        assert_eq!(unescape("第一行_x000D_\n第二行".into()), "第一行\n第二行");
        assert_eq!(unescape("a_x_b_x005F_x000D_".into()), "a_x_b_x000D_");
    }

    #[test]
    fn 日期的序号() {
        assert_eq!(date_text(1.0, false), "1900-01-01");
        assert_eq!(date_text(59.0, false), "1900-02-28");
        assert_eq!(date_text(61.0, false), "1900-03-01");
        assert_eq!(date_text(25_569.0, false), "1970-01-01");
        assert_eq!(date_text(0.75, false), "18:00:00");
        assert_eq!(date_text(0.0, true), "00:00:00");
        assert_eq!(date_text(1.0, true), "1904-01-02");
        assert_eq!(column("A1"), Some(0));
        assert_eq!(column("AB12"), Some(27));
    }
}
