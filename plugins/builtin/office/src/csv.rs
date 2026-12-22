//! `.csv`、`.tsv` → 一张表。编码照文件页的认法（UTF-8、UTF-16、GB18030：中文版 Excel 存的是它），隔开的
//! 是逗号、分号、制表符还是竖线照前面几行认。

use std::path::Path;

use fr_core::preview::{Format, Preview, Sheet};
use fr_core::textfile;
use fr_plugin::rpc::RpcError;

use crate::pack::{Fallible, broken};

/// 最多给这么多行、这么多列，和 Excel 的一样
const ROWS: usize = 2000;
const COLS: usize = 200;
/// 再大的不读
const FILE_MAX: u64 = 64 * 1024 * 1024;
/// 认隔开的符号时看前面几行
const PROBE: usize = 20;

pub fn convert(path: &Path, tabs: bool, limit: usize) -> Fallible<Preview> {
    let other = |err: std::io::Error| RpcError::other(err.to_string());
    if std::fs::metadata(path).map_err(other)?.len() > FILE_MAX {
        return Err(RpcError::new(RpcError::TOO_BIG, "文件过大").en("The file is too large"));
    }
    let bytes = std::fs::read(path).map_err(other)?;
    let text = textfile::decode(&bytes).ok_or_else(broken)?.text;
    let mark = match tabs {
        true => '\t',
        false => separator(&text),
    };
    let mut sheet = Sheet::default();
    let (mut used, mut count, mut last, mut width) = (0usize, 0usize, 0usize, 0usize);
    for mut row in Records::new(&text, mark) {
        count += 1;
        while row.last().is_some_and(String::is_empty) {
            row.pop();
        }
        if !row.is_empty() {
            last = count;
        }
        width = width.max(row.len());
        // 前面的到了上限，后面的只数有几行
        if sheet.rows.len() + 1 < count || sheet.rows.len() >= ROWS {
            continue;
        }
        row.truncate(COLS);
        used += row.iter().map(|cell| cell.len() + 1).sum::<usize>();
        if used <= limit {
            sheet.rows.push(row);
        }
    }
    // 末尾的空行不算
    sheet.rows.truncate(last);
    sheet.more = (last - sheet.rows.len()) as u32;
    sheet.more_cols = width.saturating_sub(COLS) as u32;
    sheet.head = sheet.looks_headed();
    let cut = sheet.more > 0 || sheet.more_cols > 0;
    Ok(Preview {
        format: Format::Sheets,
        sheets: vec![sheet],
        cut,
        ..Preview::default()
    })
}

/// 隔开的是哪个：前面几行里，照它分出来的列数和头一行一样的最多；一样多的取分得更细的。
fn separator(text: &str) -> char {
    let score = |mark: char| {
        let widths: Vec<usize> = (Records::new(text, mark).take(PROBE))
            .map(|row| row.len())
            .collect();
        match widths.first() {
            Some(&first) if first > 1 => {
                (widths.iter().filter(|one| **one == first).count(), first)
            }
            _ => (0, 0),
        }
    };
    let mut best = (',', score(','));
    for mark in [';', '\t', '|'] {
        let got = score(mark);
        if got > best.1 {
            best = (mark, got);
        }
    }
    best.0
}

/// 一行行的格子（RFC 4180）：引号括起来的格子里可以有隔开的符号和换行，里面的引号写两个。
struct Records<'a> {
    rest: std::str::Chars<'a>,
    mark: char,
}

impl<'a> Records<'a> {
    fn new(text: &'a str, mark: char) -> Records<'a> {
        Records {
            rest: text.chars(),
            mark,
        }
    }
}

impl Iterator for Records<'_> {
    type Item = Vec<String>;

    fn next(&mut self) -> Option<Vec<String>> {
        if self.rest.as_str().is_empty() {
            return None;
        }
        let (mut row, mut cell, mut quoted) = (Vec::new(), String::new(), false);
        while let Some(ch) = self.rest.next() {
            match ch {
                '"' if quoted => match self.rest.as_str().starts_with('"') {
                    true => cell.extend(self.rest.next()),
                    false => quoted = false,
                },
                _ if quoted => cell.push(ch),
                '"' if cell.is_empty() => quoted = true,
                '\n' => break,
                _ if ch == self.mark => row.push(std::mem::take(&mut cell)),
                _ => cell.push(ch),
            }
        }
        row.push(cell);
        Some(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(name: &str, bytes: &[u8], limit: usize) -> Fallible<Preview> {
        let path = std::env::temp_dir().join(format!("kuai-csv-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let done = crate::convert(&path, limit);
        let _ = std::fs::remove_file(&path);
        done
    }

    fn rows(name: &str, bytes: &[u8]) -> Vec<Vec<String>> {
        read(name, bytes, 1 << 20).unwrap().sheets.remove(0).rows
    }

    #[test]
    fn 引号_换行_隔开的符号_编码() {
        let text = "编号,说明\r\n1,\"a,\"\"b\"\"\r\n第二行\"\r\n\r\n2,\r\n";
        let preview = read("a.csv", text.as_bytes(), 1 << 20).unwrap();
        let sheet = &preview.sheets[0];
        assert_eq!(sheet.rows[1], ["1", "a,\"b\"\n第二行"]);
        assert!(sheet.rows[2].is_empty() && sheet.rows[3] == ["2"]);
        assert!(sheet.head && !preview.cut && !preview.plain);
        assert_eq!(rows("b.csv", b"a;b\n1;2,5\n")[1], ["1", "2,5"]);
        assert_eq!(rows("c.TSV", b"a,b\tc\n")[0], ["a,b", "c"]);
        assert_eq!(rows("d.csv", b"\xb1\xe0\xba\xc5,x\n")[0], ["编号", "x"]);
        assert_eq!(rows("e.csv", b"\xff\xfea\0,\0b\0")[0], ["a", "b"]);
        let err = read("f.csv", b"a\0b", 9).unwrap_err();
        assert_eq!(err.code, RpcError::BROKEN);
    }

    #[test]
    fn 太多的只给前面的() {
        let text: String = (0..3000).map(|n| format!("{n},x\n")).collect();
        let preview = read("g.csv", text.as_bytes(), 1 << 20).unwrap();
        let sheet = &preview.sheets[0];
        assert_eq!((sheet.rows.len(), sheet.more), (ROWS, 1000));
        assert!(preview.cut && !sheet.head);
        let preview = read("h.csv", text.as_bytes(), 40).unwrap();
        assert_eq!(
            preview.sheets[0].rows.len() + preview.sheets[0].more as usize,
            3000
        );
        assert!(preview.sheets[0].rows.len() < 12);
    }
}
