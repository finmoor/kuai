//! 文件预览：不能直接显示的文件（Word、Excel、PowerPoint……）由主机上的插件转成能画的东西：文字、
//! Markdown、表格、网页（`fs.preview`）。插件只做转换，画是各端的事。
//!
//! 同一个接口两种用途：给人看（[`Purpose::View`]），给 AI 程序读（[`Purpose::Agent`]：要纯文字、短些）。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::protocol::ErrorCode;
use crate::tf;

/// 方法名：参数是 `repo`、`path`（同 `fs.read`）和 `purpose`，回 [`Preview`]。
pub const METHOD: &str = "fs.preview";

/// 给人看的最多给这么多字节的内容；给 AI 程序读的少些
pub const VIEW_MAX: usize = 2 * 1024 * 1024;
pub const AGENT_MAX: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Purpose {
    /// 给人看
    #[default]
    View,
    /// 给 AI 程序读
    Agent,
}

impl Purpose {
    /// 这种用途最多给多少字节的内容。
    pub fn limit(self) -> usize {
        match self {
            Purpose::View => VIEW_MAX,
            Purpose::Agent => AGENT_MAX,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// 纯文字（[`Preview::text`]）
    #[default]
    Text,
    /// Markdown（[`Preview::text`]）
    Markdown,
    /// 表格（[`Preview::sheets`]）
    Sheets,
    /// 一份不联网、不跑脚本也能看的网页（[`Preview::text`]）
    Html,
}

/// 转换的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preview {
    #[serde(default)]
    pub format: Format,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sheets: Vec<Sheet>,
    /// 内容太多，没给全
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// 一页一页的（演示文稿）：一共几页，给了前几页；不分页的是 0
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pages: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pages_shown: u32,
    /// 只带了文字和表格，样式、图片没带
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plain: bool,
    /// 后面没给的工作表有几张
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more_sheets: u32,
    /// 由谁转的：`插件/编号`（kuaid 填）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
}

/// 一张表：一行行的格子，每格是显示的字。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sheet {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub rows: Vec<Vec<String>>,
    /// 头一行是列名：不算进行数，比较两版时照它对列
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub head: bool,
    /// 后面没给的行数
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more: u32,
    /// 右边没给的列数
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more_cols: u32,
}

/// 表格里的一列，各端照它量列宽。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    /// A、B……AA
    pub name: String,
    /// 这一列里显示出来最宽的那格的字（太长的只留开头）
    pub widest: String,
}

/// 一格最多拿这么多格子宽的字去量（列宽有上限，再长也是截断）
const WIDEST_MAX: usize = 80;

/// 一张表最多留这么多列、这么多格，再多的不要：比较两版时要一列列、一行行地对
pub const COLS_MAX: usize = 1000;
pub const CELLS_MAX: usize = 1_000_000;

fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl Preview {
    /// 太大的表截到 [`COLS_MAX`]、[`CELLS_MAX`]：插件不一定自己截了。
    pub fn fit(&mut self) {
        for sheet in &mut self.sheets {
            let width = sheet.width();
            if width > COLS_MAX {
                sheet.rows.iter_mut().for_each(|row| row.truncate(COLS_MAX));
                let cut = u32::try_from(width - COLS_MAX).unwrap_or(u32::MAX);
                sheet.more_cols = sheet.more_cols.saturating_add(cut);
            }
            let rows = CELLS_MAX / width.clamp(1, COLS_MAX);
            if sheet.rows.len() > rows {
                let cut = u32::try_from(sheet.rows.len() - rows).unwrap_or(u32::MAX);
                sheet.rows.truncate(rows);
                sheet.more = sheet.more.saturating_add(cut);
            }
        }
    }

    /// 状态条上写的：几页、没给全、只有文字和表格。表格的在 [`Sheet::note`]，这里只有后面没给的工作表。
    pub fn note(&self) -> String {
        let mut parts = Vec::new();
        if self.format == Format::Sheets {
            if self.more_sheets > 0 {
                parts.push(tf!("另有 {n} 个工作表未显示", n = self.more_sheets));
            }
            return parts.join(" · ");
        }
        match (self.pages, self.pages_shown) {
            (0, _) if self.cut => parts.push(tr("内容过长，已截断").to_string()),
            (0, _) => {}
            (n, shown) if shown < n => {
                parts.push(tf!("共 {n} 页 · 显示前 {shown} 页", n, shown));
            }
            (n, _) => parts.push(tf!("共 {n} 页", n)),
        }
        if self.plain {
            parts.push(tr("仅显示文字和表格").to_string());
        }
        parts.join(" · ")
    }

    /// 一个字也没有（只有图片的文档、没有工作表的表格文件）。
    pub fn is_blank(&self) -> bool {
        match self.format {
            Format::Sheets => self.sheets.is_empty(),
            _ => self.text.trim().is_empty(),
        }
    }

    /// 写成一段文字（命令行输出、给 AI 程序读）：表格一张一节，格子用制表符隔开。
    pub fn plain(&self) -> String {
        if self.format != Format::Sheets {
            return self.text.clone();
        }
        let mut out = String::new();
        for sheet in &self.sheets {
            if self.sheets.len() > 1 || !sheet.name.is_empty() {
                out.push_str(&format!("# {}\n", sheet.name));
            }
            for row in &sheet.rows {
                out.push_str(&row.join("\t"));
                out.push('\n');
            }
            if sheet.more > 0 {
                out.push_str(&format!("… +{}\n", sheet.more));
            }
            out.push('\n');
        }
        out
    }
}

impl Sheet {
    /// 头一行像不像列名：每一列都有字、都不是数、没有重复，下面还有行。文件里没写明哪行是列名的
    /// （CSV、Excel）照它定。
    pub fn looks_headed(&self) -> bool {
        let Some((first, rest)) = self.rows.split_first() else {
            return false;
        };
        let mut seen = std::collections::HashSet::new();
        first.len() > 1
            && first.len() == self.width()
            && !rest.is_empty()
            && (first.iter().map(|cell| cell.trim())).all(|cell| {
                !cell.is_empty() && !cell.contains('\n') && !is_number(cell) && seen.insert(cell)
            })
    }

    /// 一共几行、几列给了多少；空表是空的。
    pub fn note(&self) -> String {
        let shown = self.rows.len().saturating_sub(self.head as usize);
        if shown == 0 && self.more == 0 {
            return String::new();
        }
        let mut parts = Vec::new();
        let n = shown + self.more as usize;
        parts.push(match self.more {
            0 => tf!("共 {n} 行", n),
            _ => tf!("共 {n} 行 · 显示前 {shown} 行", n, shown),
        });
        if self.more_cols > 0 {
            let shown = self.width();
            let n = shown + self.more_cols as usize;
            parts.push(tf!("共 {n} 列 · 显示前 {shown} 列", n, shown));
        }
        parts.join(" · ")
    }

    /// 表尾写的一行：后面还有几行没给；给全了是空的。
    pub fn tail(&self) -> String {
        match self.more {
            0 => String::new(),
            n => tf!("后面 {n} 行未显示", n),
        }
    }

    /// 最宽的一行有几格。
    pub fn width(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0)
    }

    /// 各列的名字和最宽的一格。
    pub fn columns(&self) -> Vec<Column> {
        (0..self.width())
            .map(|col| Column {
                name: column_name(col),
                widest: widest(
                    self.rows
                        .iter()
                        .filter_map(|row| row.get(col))
                        .map(String::as_str),
                ),
            })
            .collect()
    }

    /// 哪些格子里有 `needle`（`case`：区分大小写）：（行、列），一行一行往下，最多
    /// [`MAX_HITS`](crate::diff_find::MAX_HITS) 个。
    pub fn find(&self, needle: &str, case: bool) -> Vec<(usize, usize)> {
        let has = |cell: &str| !crate::diff_find::occurrences(cell, needle, case, 1).is_empty();
        (self.rows.iter().enumerate())
            .flat_map(|(at, row)| {
                row.iter()
                    .enumerate()
                    .map(move |(col, cell)| (at, col, cell))
            })
            .filter(|(_, _, cell)| has(cell))
            .map(|(at, col, _)| (at, col))
            .take(crate::diff_find::MAX_HITS)
            .collect()
    }
}

/// 几格里显示出来最宽的那格的字，写成一行（太长的只留开头）。
pub(crate) fn widest<'a>(of: impl IntoIterator<Item = &'a str>) -> String {
    let mut found = (0, "");
    for cell in of {
        // 界面的字体里数字、字母比半个汉字宽一点（23 比 40）：「1599」比「单价」宽
        if cell.len() * 23 > found.0 {
            let (width, end) = cells(cell, WIDEST_MAX);
            let narrow = 2 * cell[..end].chars().count() - width;
            let width = width * 20 + narrow * 3;
            if width > found.0 {
                found = (width, cell);
            }
        }
    }
    one_line(&found.1[..cells(found.1, WIDEST_MAX).1])
}

/// 字占几个格子宽（中日韩的字算两格），最多数到 `max`；第二项是数到哪个字节。
fn cells(text: &str, max: usize) -> (usize, usize) {
    let mut width = 0;
    for (at, ch) in text.char_indices() {
        if width >= max {
            return (width, at);
        }
        width += match ch as u32 {
            0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 => 2,
            0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 => 2,
            0x1F300..=0x1FAFF | 0x20000..=0x3FFFD => 2,
            _ => 1,
        };
    }
    (width, text.len())
}

/// 格子里的字画成一行：换行、制表符换成空格。
pub fn one_line(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\n', '\r', '\t'], " ")
}

/// 第几列（从 0 起）的名字：A……Z、AA……
pub fn column_name(at: usize) -> String {
    let (mut at, mut name) = (at + 1, Vec::new());
    while at > 0 {
        at -= 1;
        name.push(b'A' + (at % 26) as u8);
        at /= 26;
    }
    name.reverse();
    String::from_utf8(name).unwrap_or_default()
}

/// 格子里是一个数（靠右画）：整数、小数、科学记数。
pub fn is_number(text: &str) -> bool {
    let text = text.trim();
    text.contains(|ch: char| ch.is_ascii_digit())
        && text.starts_with(|ch: char| ch.is_ascii_digit() || matches!(ch, '-' | '+' | '.'))
        && text.parse::<f64>().is_ok_and(f64::is_finite)
}

/// 问 `fs.preview` 没成是怎么回事。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// 没有插件能转这种文件（刚停用了）：照不能显示的文件画
    None,
    /// 转不了，这是给人看的原因（文件坏了、太大……）
    Why(String),
    /// 没问到（断线了），可以重试
    Failed(String),
}

impl Refusal {
    pub fn of(err: &anyhow::Error) -> Refusal {
        let said = || crate::protocol::ApiError::from_anyhow(err).message;
        match crate::protocol::ApiError::code_of(err) {
            Some(ErrorCode::Unsupported) => Refusal::None,
            Some(_) => Refusal::Why(said()),
            None => Refusal::Failed(said()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(rows: &[&[&str]]) -> Sheet {
        Sheet {
            rows: (rows.iter())
                .map(|row| row.iter().map(|cell| cell.to_string()).collect())
                .collect(),
            ..Sheet::default()
        }
    }

    #[test]
    fn 列的名字() {
        let names: Vec<String> = [0, 25, 26, 51, 52, 701, 702].map(column_name).to_vec();
        assert_eq!(names, ["A", "Z", "AA", "AZ", "BA", "ZZ", "AAA"]);
    }

    #[test]
    fn 各列最宽的一格_照显示的宽() {
        let long = "长".repeat(100);
        let table = sheet(&[&["abcde", "x"], &["中文字", "", &long], &["", "a\nb"]]);
        let columns = table.columns();
        // 三个汉字六格宽，比五个字母宽
        assert_eq!(columns[0].widest, "中文字");
        assert_eq!(columns[1].widest, "a b");
        assert_eq!(columns[2].widest.chars().count(), 40);
        assert_eq!(columns[2].name, "C");
        let prices = sheet(&[&["单价"], &["399"], &["1599"]]).columns();
        assert_eq!(prices[0].widest, "1599");
    }

    #[test]
    fn 哪些算数() {
        for yes in ["300", "-0.25", "1.5E+20", ".5"] {
            assert!(is_number(yes), "{yes}");
        }
        for no in [
            "",
            "inf",
            "NaN",
            "1,200",
            "2026-03-01",
            "12 个",
            "TRUE",
            "e5",
        ] {
            assert!(!is_number(no), "{no}");
        }
    }

    #[test]
    fn 头一行像不像列名() {
        assert!(sheet(&[&["编号", "单价"], &["P-1", "3"], &["P-2"]]).looks_headed());
        let no: [&[&[&str]]; 6] = [
            &[&["编号", "单价"]],
            &[&["说明"], &["含税"]],
            &[&["报价单"], &["编号", "单价"]],
            &[&["2026", "单价"], &["1", "2"]],
            &[&["单价", "单价"], &["1", "2"]],
            &[&["编号", ""], &["1", "2"]],
        ];
        for rows in no {
            assert!(!sheet(rows).looks_headed(), "{rows:?}");
        }
        assert!(!Sheet::default().looks_headed());
    }

    #[test]
    fn 太宽太长的表截断_写明还有多少() {
        let row = vec!["x".to_string(); COLS_MAX + 5];
        let mut preview = Preview {
            sheets: vec![Sheet {
                rows: vec![row; 1002],
                more_cols: 1,
                ..Sheet::default()
            }],
            ..Preview::default()
        };
        preview.fit();
        let table = &preview.sheets[0];
        assert_eq!((table.width(), table.more_cols), (COLS_MAX, 6));
        assert_eq!((table.rows.len(), table.more), (1000, 2));
        // 平常的不动
        let before = preview.clone();
        preview.fit();
        assert_eq!(preview, before);
    }

    #[test]
    fn 没给全的写明() {
        let _lang = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
        let mut table = sheet(&[&["a", "b"], &["Ab"]]);
        assert_eq!(table.note(), "共 2 行");
        assert_eq!(table.tail(), "");
        assert_eq!(table.find("AB", false), [(1, 0)]);
        assert_eq!(table.find("b", false), [(0, 1), (1, 0)]);
        assert!(table.find("AB", true).is_empty());
        assert!(table.find("", false).is_empty());
        // 列名不算一行
        table.head = true;
        assert_eq!(table.note(), "共 1 行");
        table.head = false;
        table.more = 8;
        table.more_cols = 3;
        assert_eq!(
            table.note(),
            "共 10 行 · 显示前 2 行 · 共 5 列 · 显示前 2 列"
        );
        assert_eq!(table.tail(), "后面 8 行未显示");
        assert_eq!(Sheet::default().note(), "");

        let deck = Preview {
            format: Format::Markdown,
            pages: 30,
            pages_shown: 12,
            plain: true,
            cut: true,
            ..Preview::default()
        };
        assert_eq!(deck.note(), "共 30 页 · 显示前 12 页 · 仅显示文字和表格");
    }
}
