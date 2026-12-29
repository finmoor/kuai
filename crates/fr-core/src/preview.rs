//! 文件预览：不能直接显示的文件（Word、Excel、PowerPoint……）由主机上的插件转成能画的东西：文字、
//! Markdown、表格、网页（`fs.preview`）。插件只做转换，画是各端的事。
//!
//! 同一个接口两种用途：给人看（[`Purpose::View`]），给 AI 程序读（[`Purpose::Agent`]：要纯文字、短些）。
//!
//! 照原样画要的（Word 的网页、表格在文件里的样子）客户端说了画得了（[`Accept`]）才给：旧版本、不嵌网页的端
//! 拿到的还是 Markdown 和只有字的表格；旧的 kuaid 不认得 `accept`，也照旧回。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::outline::Heading;
use crate::protocol::ErrorCode;
use crate::tf;

/// 方法名：参数是 `repo`、`path`（同 `fs.read`）、`purpose` 和 `accept`（[`Accept`] 的数组），回 [`Preview`]。
pub const METHOD: &str = "fs.preview";

/// 给人看的最多给这么多字节的内容；给 AI 程序读的少些
pub const VIEW_MAX: usize = 2 * 1024 * 1024;
pub const AGENT_MAX: usize = 256 * 1024;
/// 网页里的图片另算，写成 `data:` 以后合起来最多这么多字节
pub const IMAGES_MAX: usize = 8 * 1024 * 1024;

/// 客户端另外画得了什么。给 AI 程序读的不看它。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Accept {
    /// 带图片、样式的网页：不给它时，能转成网页的（Word）转成 Markdown
    Html,
    /// 表格在文件里的样子（[`Sheet::look`]）
    Look,
    /// 不认得的
    #[serde(other)]
    Unknown,
}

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
    /// 网页里的标题，各带着元素的 `id`；别的格式各端自己照文字列（[`crate::outline::of`]）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outline: Vec<Heading>,
    /// 文件里有页眉、页脚、批注，没带
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub body_only: bool,
    /// 由谁转的：`插件/编号`（kuaid 填）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
}

/// 一张表：一行行的格子，每格是显示的字。Excel 的是没有套数字格式的值（日期除外），套好的在
/// [`Look::shown`]；要显示的字用 [`Sheet::text`] 取。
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
    /// 在文件里的样子（客户端给了 [`Accept::Look`]、文件里有才有）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<Box<Look>>,
}

/// 一张表在文件里的样子。行、列都从 0 起；一格一格、一行一行的几样和 [`Sheet::rows`] 对着，末尾没有的不写。
/// 合并的格子、只有底色的格子可以伸到 `rows` 外面，一共几行几列见 [`Sheet::size`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// 用到的各种样式
    #[serde(skip_serializing_if = "unset")]
    pub styles: Vec<CellStyle>,
    /// 各格用 `styles` 里的第几个，从 1 起；0 是都照默认
    #[serde(skip_serializing_if = "unset")]
    pub cells: Vec<Vec<u16>>,
    /// 照数字格式显示的字；null 是和 `rows` 里的一样
    #[serde(skip_serializing_if = "unset")]
    pub shown: Vec<Vec<Option<String>>>,
    /// 合并的格子。盖住的那些格不画
    #[serde(skip_serializing_if = "unset")]
    pub merges: Vec<Merge>,
    /// 各列多宽（像素）；0 是文件里没定，照内容
    #[serde(skip_serializing_if = "unset")]
    pub widths: Vec<u16>,
    /// 各行多高（像素）；0 是照默认
    #[serde(skip_serializing_if = "unset")]
    pub heights: Vec<u16>,
    /// 隐藏的行、列
    #[serde(skip_serializing_if = "unset")]
    pub hidden_rows: Vec<u32>,
    #[serde(skip_serializing_if = "unset")]
    pub hidden_cols: Vec<u32>,
    /// 冻结前几行、前几列
    #[serde(skip_serializing_if = "unset")]
    pub freeze_rows: u32,
    #[serde(skip_serializing_if = "unset")]
    pub freeze_cols: u32,
    /// 这张工作表是隐藏的
    #[serde(skip_serializing_if = "unset")]
    pub hidden: bool,
}

/// 格子的样式。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct CellStyle {
    /// 格子里是数（求和时算它，值照 `rows` 里的）。日期、写成文字的数字不是
    #[serde(skip_serializing_if = "unset")]
    pub number: bool,
    /// 靠哪边：没写的靠左。数靠右、真假居中的也照样写着
    #[serde(skip_serializing_if = "unset")]
    pub align: Option<Align>,
    /// 上下靠哪边：没写的靠下
    #[serde(skip_serializing_if = "unset")]
    pub valign: Option<Valign>,
    /// 自动换行
    #[serde(skip_serializing_if = "unset")]
    pub wrap: bool,
    /// 缩进几级
    #[serde(skip_serializing_if = "unset")]
    pub indent: u8,
    #[serde(skip_serializing_if = "unset")]
    pub bold: bool,
    #[serde(skip_serializing_if = "unset")]
    pub italic: bool,
    #[serde(skip_serializing_if = "unset")]
    pub underline: bool,
    #[serde(skip_serializing_if = "unset")]
    pub strike: bool,
    /// 字号是默认的百分之几；0 是一样大
    #[serde(skip_serializing_if = "unset")]
    pub size: u16,
    /// 字色，`#rrggbb`。没写的是默认的：有底色的画黑字，没有底色的照主题
    #[serde(skip_serializing_if = "unset")]
    pub color: String,
    /// 底色，`#rrggbb`
    #[serde(skip_serializing_if = "unset")]
    pub fill: String,
}

pub use crate::view::Align;

/// 上下靠哪边。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Valign {
    Top,
    Middle,
}

/// 一块合并的格子：左上角在哪、占几行几列。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merge {
    pub row: u32,
    pub col: u32,
    pub rows: u32,
    pub cols: u32,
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

fn unset<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl Preview {
    /// 太大的表截到 [`COLS_MAX`]、[`CELLS_MAX`]：插件不一定自己截了。
    pub fn fit(&mut self) {
        for sheet in &mut self.sheets {
            if let Some(look) = &mut sheet.look {
                look.fit(CELLS_MAX, COLS_MAX);
            }
            let width = sheet.width();
            if width > COLS_MAX {
                sheet.rows.iter_mut().for_each(|row| row.truncate(COLS_MAX));
                let cut = u32::try_from(width - COLS_MAX).unwrap_or(u32::MAX);
                sheet.more_cols = sheet.more_cols.saturating_add(cut);
            }
            let rows = CELLS_MAX / sheet.size().1.clamp(1, COLS_MAX);
            if sheet.rows.len() > rows {
                let cut = u32::try_from(sheet.rows.len() - rows).unwrap_or(u32::MAX);
                sheet.rows.truncate(rows);
                sheet.more = sheet.more.saturating_add(cut);
            }
            if let Some(look) = &mut sheet.look {
                look.fit(rows, COLS_MAX);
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
        } else if self.body_only {
            parts.push(tr("未显示页眉、页脚和批注").to_string());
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

impl Look {
    /// 截到 `rows` 行、`cols` 列。
    fn fit(&mut self, rows: usize, cols: usize) {
        self.cells.truncate(rows);
        self.cells.iter_mut().for_each(|row| row.truncate(cols));
        self.shown.truncate(rows);
        self.shown.iter_mut().for_each(|row| row.truncate(cols));
        self.heights.truncate(rows);
        self.widths.truncate(cols);
        let (rows, cols) = (rows as u32, cols as u32);
        self.hidden_rows.retain(|at| *at < rows);
        self.hidden_cols.retain(|at| *at < cols);
        self.merges
            .retain(|one| one.row < rows && one.col < cols && one.rows > 0 && one.cols > 0);
        for one in &mut self.merges {
            one.rows = one.rows.min(rows - one.row);
            one.cols = one.cols.min(cols - one.col);
        }
    }

    /// 什么都没有：和不带一样。
    pub fn is_empty(&self) -> bool {
        *self == Look::default()
    }
}

/// 选中的几格数字写成一句：「求和 …… · 平均 …… · 计数 ……」，不到两个数的是空的。`values` 是各格在
/// [`Sheet::rows`] 里的值（不是显示的字）；不是数的跳过。
pub fn tally<'a>(values: impl IntoIterator<Item = &'a str>) -> String {
    let (mut sum, mut count) = (0f64, 0usize);
    for value in values {
        if let Some(value) = number(value) {
            sum += value;
            count += 1;
        }
    }
    if count < 2 || !sum.is_finite() {
        return String::new();
    }
    let mean = amount(sum / count as f64);
    let (sum, count) = (amount(sum), crate::quota::grouped(count as f64, 0));
    tf!("求和 {sum} · 平均 {mean} · 计数 {count}", sum, mean, count)
}

/// 一格里的数。只认十进制的写法：`inf`、`nan` 是字。
pub fn number(text: &str) -> Option<f64> {
    let text = text.trim();
    let plain =
        |byte: u8| byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.' | b'e' | b'E');
    if !text.bytes().any(|byte| byte.is_ascii_digit()) || !text.bytes().all(plain) {
        return None;
    }
    text.parse().ok().filter(|value: &f64| value.is_finite())
}

/// 算出来的数：有效数字最多 12 位（小数加起来的零头不露出来），带千分位；很大、很小的写成科学计数法。
fn amount(value: f64) -> String {
    let size = value.abs();
    if size == 0.0 {
        return "0".into();
    }
    if !(1e-6..1e15).contains(&size) {
        return format!("{value:e}");
    }
    let whole = size.log10().floor() as i32 + 1;
    let text = format!("{value:.*}", (12 - whole).clamp(0, 12) as usize);
    let (whole, rest) = text.split_once('.').unwrap_or((&text, ""));
    let (sign, digits) = match whole.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", whole),
    };
    let mut out = sign.to_string();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    let rest = rest.trim_end_matches('0');
    if !rest.is_empty() {
        out.push('.');
        out.push_str(rest);
    }
    out
}

/// 没有底色的格子里，字色（`#rrggbb`）在界面的底色 `back` 上看不清的，往 `front`（界面的字色）靠到看得清为止：
/// 文件里的颜色是照白底定的，深色界面上深蓝、深红看不见。认不出的原样回。
pub fn readable(color: &str, back: &str, front: &str) -> String {
    let (Some(ink), Some(back), Some(front)) = (rgb(color), rgb(back), rgb(front)) else {
        return color.to_string();
    };
    for step in 0..=10 {
        let share = f64::from(step) / 10.0;
        let mixed = [0, 1, 2].map(|at| ink[at] + (front[at] - ink[at]) * share);
        if contrast(mixed, back) >= 4.5 || step == 10 {
            let [r, g, b] = mixed.map(|part| part.round() as u8);
            return format!("#{r:02x}{g:02x}{b:02x}");
        }
    }
    unreachable!()
}

fn rgb(color: &str) -> Option<[f64; 3]> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let part = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok().map(f64::from);
    Some([part(0)?, part(2)?, part(4)?])
}

/// 两种颜色的对比度（WCAG 的算法），1～21。
fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let light = |color: [f64; 3]| {
        let [r, g, b] = color.map(|part| {
            let part = part / 255.0;
            match part <= 0.04045 {
                true => part / 12.92,
                false => ((part + 0.055) / 1.055).powf(2.4),
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

impl Sheet {
    /// 第 `row` 行、第 `col` 列显示的字：套好数字格式的，没有就是 `rows` 里的。
    pub fn text(&self, row: usize, col: usize) -> &str {
        let shown = (self.look.as_ref()).and_then(|look| look.shown.get(row)?.get(col)?.as_deref());
        shown.unwrap_or_else(|| {
            (self.rows.get(row))
                .and_then(|row| row.get(col))
                .map_or("", String::as_str)
        })
    }

    /// 第 `row` 行、第 `col` 列的样式。
    pub fn style(&self, row: usize, col: usize) -> Option<&CellStyle> {
        let look = self.look.as_ref()?;
        let at = *look.cells.get(row)?.get(col)?;
        look.styles.get(usize::from(at).checked_sub(1)?)
    }

    /// 要画几行、几列：`rows` 外面还有合并的格子、底色的算在内。
    pub fn size(&self) -> (usize, usize) {
        let (mut rows, mut cols) = (self.rows.len(), self.width());
        if let Some(look) = &self.look {
            rows = rows.max(look.cells.len());
            cols = cols.max(look.cells.iter().map(Vec::len).max().unwrap_or(0));
            for one in &look.merges {
                rows = rows.max((one.row as usize).saturating_add(one.rows as usize));
                cols = cols.max((one.col as usize).saturating_add(one.cols as usize));
            }
        }
        (rows, cols)
    }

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

    /// 各列的名字和最宽的一格。横着合并的不算进它起头的那一列。
    pub fn columns(&self) -> Vec<Column> {
        let (rows, cols) = self.size();
        let wide: std::collections::HashSet<(usize, usize)> = (self.look.iter())
            .flat_map(|look| &look.merges)
            .filter(|one| one.cols > 1)
            .map(|one| (one.row as usize, one.col as usize))
            .collect();
        (0..cols)
            .map(|col| Column {
                name: column_name(col),
                widest: widest(
                    (0..rows.min(self.rows.len()))
                        .filter(|row| !wide.contains(&(*row, col)))
                        .map(|row| self.text(row, col)),
                ),
            })
            .collect()
    }

    /// 哪些格子显示的字里有 `needle`（`case`：区分大小写）：（行、列），一行一行往下，最多
    /// [`MAX_HITS`](crate::diff_find::MAX_HITS) 个。
    pub fn find(&self, needle: &str, case: bool) -> Vec<(usize, usize)> {
        let has = |cell: &str| !crate::diff_find::occurrences(cell, needle, case, 1).is_empty();
        (self.rows.iter().enumerate())
            .flat_map(|(at, row)| (0..row.len()).map(move |col| (at, col)))
            .filter(|(at, col)| has(self.text(*at, *col)))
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
    fn 在文件里的样子_显示的字_样式_几行几列() {
        let mut table = sheet(&[&["预算", "", "0.5"], &["1200", "x"]]);
        let styles = vec![CellStyle {
            number: true,
            align: Some(Align::Right),
            ..CellStyle::default()
        }];
        let merge = |row, col, rows, cols| Merge {
            row,
            col,
            rows,
            cols,
        };
        let look = Look {
            styles,
            cells: vec![vec![0, 0, 1], vec![1, 0, 9]],
            shown: vec![
                vec![None, None, Some("50%".into())],
                vec![Some("1,200.00".into())],
            ],
            merges: vec![merge(0, 0, 1, 2), merge(1, 1, 3, 5)],
            ..Look::default()
        };
        assert!(!look.is_empty() && Look::default().is_empty());
        table.look = Some(Box::new(look));
        assert_eq!((table.text(0, 2), table.text(0, 0)), ("50%", "预算"));
        assert_eq!((table.text(1, 0), table.text(7, 7)), ("1,200.00", ""));
        assert!(table.style(0, 2).unwrap().number);
        // 没有的样式不出错
        assert_eq!((table.style(1, 2), table.style(0, 0)), (None, None));
        assert_eq!(table.size(), (4, 6));
        // 查找、量列宽照显示的字；横着合并的不算进第一列
        assert_eq!(table.find("1,2", false), [(1, 0)]);
        let columns = table.columns();
        assert_eq!((columns.len(), columns[0].widest.as_str()), (6, "1,200.00"));

        // 没有的不写
        let text = serde_json::to_string(&table).unwrap();
        assert!(
            !text.contains("hidden") && !text.contains("\"bold\""),
            "{text}"
        );
        assert_eq!(serde_json::from_str::<Sheet>(&text).unwrap(), table);
        assert!(
            !serde_json::to_string(&sheet(&[&["a"]]))
                .unwrap()
                .contains("look")
        );

        // 插件写得离谱的截掉
        let look = table.look.as_mut().unwrap();
        look.merges = vec![
            merge(0, 0, u32::MAX, u32::MAX),
            merge(u32::MAX, 0, 1, 1),
            merge(1, 1, 0, 1),
        ];
        look.hidden_rows = vec![1, u32::MAX];
        look.heights = vec![9; 2000];
        let mut preview = Preview {
            sheets: vec![table],
            ..Preview::default()
        };
        preview.fit();
        let (table, look) = (&preview.sheets[0], preview.sheets[0].look.as_ref().unwrap());
        assert_eq!(table.size(), (CELLS_MAX / COLS_MAX, COLS_MAX));
        assert_eq!(
            (
                look.merges.len(),
                look.hidden_rows.len(),
                look.heights.len()
            ),
            (1, 1, 1000)
        );
    }

    #[test]
    fn 选中的几格_求和_平均_计数() {
        let _lang = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
        let sum = |values: &[&str]| tally(values.iter().copied());
        assert_eq!(
            sum(&[
                "1280000",
                "1101350.5",
                "460000",
                "460000",
                "890000",
                "623000"
            ]),
            "求和 4,814,350.5 · 平均 802,391.75 · 计数 6"
        );
        // 小数的零头、别的字、不到两个
        assert_eq!(
            sum(&["0.1", "0.2", "合计", ""]),
            "求和 0.3 · 平均 0.15 · 计数 2"
        );
        assert_eq!(sum(&["5", "inf", "nan", "1e", "-"]), "");
        assert_eq!(sum(&["-1200", "200"]), "求和 -1,000 · 平均 -500 · 计数 2");
        assert_eq!(sum(&["1", "-1"]), "求和 0 · 平均 0 · 计数 2");
        assert_eq!(sum(&["1e20", "1e20"]), "求和 2e20 · 平均 1e20 · 计数 2");
        assert_eq!(sum(&["1e308", "1e308"]), "");
        assert_eq!(
            sum(&["1", "1", "2"]),
            "求和 4 · 平均 1.33333333333 · 计数 3"
        );
    }

    #[test]
    fn 字色在界面的底色上看得清() {
        let dark = |color| readable(color, "#171716", "#ecebe7");
        // 深蓝在深色上看不见：变浅，还是蓝的
        let blue = rgb(&dark("#1f3864")).unwrap();
        assert!(contrast(blue, rgb("#171716").unwrap()) >= 4.5 && blue[2] > blue[0]);
        // 本来看得清的不动
        assert_eq!(dark("#ff8080"), "#ff8080");
        assert_eq!(readable("#1f3864", "#ffffff", "#1c1b19"), "#1f3864");
        // 白字在浅色上
        assert_ne!(readable("#ffffff", "#ffffff", "#1c1b19"), "#ffffff");
        assert_eq!(dark("red"), "red");
        assert_eq!(dark("#é12345"), "#é12345");
    }

    #[test]
    fn 不认得的画法不出错() {
        let accept: Vec<Accept> = serde_json::from_str(r#"["html","look","3d"]"#).unwrap();
        assert_eq!(accept, [Accept::Html, Accept::Look, Accept::Unknown]);
        assert_eq!(
            serde_json::to_string(&accept[..2]).unwrap(),
            r#"["html","look"]"#
        );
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
