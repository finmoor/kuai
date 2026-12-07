//! 输出和交互：表格、JSON、时间的写法、确认、退出码、按名字找目标。

use std::fmt;
use std::io::{BufRead as _, IsTerminal as _, Write as _};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::schedule::Wall;
use fr_core::tf;
use serde::Serialize;
use serde_json::Value;
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

/// 全局选项。
pub struct Ctx {
    pub json: bool,
    pub quiet: bool,
    pub yes: bool,
}

/// 退出码：0 成功，1 失败，2 用法错、目标有歧义、缺确认，3 取消。
pub const FAILED: i32 = 1;
pub const USAGE: i32 = 2;
pub const CANCELLED: i32 = 3;

/// 带退出码的错误。
#[derive(Debug)]
pub struct Fail {
    pub code: i32,
    pub message: String,
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Fail {}

pub fn usage(message: impl Into<String>) -> anyhow::Error {
    Fail {
        code: USAGE,
        message: message.into(),
    }
    .into()
}

pub fn cancelled() -> anyhow::Error {
    Fail {
        code: CANCELLED,
        message: tr("已取消").into(),
    }
    .into()
}

/// 错误对应的退出码：自己标的、常驻进程回的错误码。
pub fn exit_code(err: &anyhow::Error) -> i32 {
    if let Some(fail) = err.chain().find_map(|cause| cause.downcast_ref::<Fail>()) {
        return fail.code;
    }
    match ApiError::code_of(err) {
        Some(ErrorCode::Cancelled) => CANCELLED,
        Some(ErrorCode::BadRequest) => USAGE,
        _ => FAILED,
    }
}

pub fn stdin_tty() -> bool {
    std::io::stdin().is_terminal()
}

pub fn stdout_tty() -> bool {
    std::io::stdout().is_terminal()
}

/// 能当面问人：标准输入和标准错误都是终端。
pub fn can_ask() -> bool {
    stdin_tty() && std::io::stderr().is_terminal()
}

/// 危险操作前确认：先列出影响再问。不在终端里又没带 `--yes` 的不做。
pub fn confirm(ctx: &Ctx, impact: &[String], question: &str) -> Result<()> {
    if ctx.yes {
        return Ok(());
    }
    if !can_ask() {
        return Err(usage(tr("此操作需要确认。请使用 --yes。")));
    }
    let mut err = std::io::stderr().lock();
    for line in impact {
        let _ = writeln!(err, "{line}");
    }
    let _ = write!(err, "{question} [y/N] ");
    let _ = err.flush();
    drop(err);
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(()),
        _ => Err(cancelled()),
    }
}

/// 批量的目标：`-` 换成从标准输入读的（一行一个，空行不算）。
pub fn targets(list: Vec<String>) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for item in list {
        if item != "-" {
            out.push(item);
            continue;
        }
        for line in std::io::stdin().lock().lines() {
            let line = line?;
            let line = line.trim();
            if !line.is_empty() {
                out.push(line.to_string());
            }
        }
    }
    if out.is_empty() {
        return Err(usage(tr("标准输入未提供目标")));
    }
    Ok(out)
}

/// 照编号或名字找：编号对上的优先；名字唯一才算，重名报错并列出候选（退出码 2）。
pub fn resolve<'a, T>(
    items: &'a [T],
    query: &str,
    what: &str,
    key: impl Fn(&T) -> (&str, &str),
) -> Result<&'a T> {
    if let Some(found) = items.iter().find(|item| key(item).0 == query) {
        return Ok(found);
    }
    let pick = |hits: Vec<&'a T>| -> Option<Result<&'a T>> {
        match hits.len() {
            0 => None,
            1 => Some(Ok(hits[0])),
            _ => {
                let list: Vec<String> = (hits.iter())
                    .map(|item| {
                        let (id, name) = key(item);
                        format!("  {id}  {name}")
                    })
                    .collect();
                let head = tf!(
                    "「{query}」匹配多个{what}。请使用编号：",
                    query = query,
                    what = what
                );
                Some(Err(usage(format!("{head}\n{}", list.join("\n")))))
            }
        }
    };
    let exact = items.iter().filter(|item| key(item).1 == query).collect();
    if let Some(found) = pick(exact) {
        return found;
    }
    let lower = query.to_lowercase();
    let loose = (items.iter())
        .filter(|item| key(item).1.to_lowercase() == lower)
        .collect();
    if let Some(found) = pick(loose) {
        return found;
    }
    Err(not_found(what, query))
}

/// 「未找到{对象}：{名字}」。
pub fn not_found(what: &str, query: &str) -> anyhow::Error {
    ApiError::new(
        ErrorCode::NotFound,
        tf!("未找到{what}：{query}", what = what, query = query),
    )
    .into()
}

/// 输出 JSON（单个结果）。
pub fn json(value: &impl Serialize) -> Result<()> {
    let mut out = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, value)?;
    writeln!(out)?;
    Ok(())
}

/// 输出一行 JSON（持续输出用 JSON Lines）。
pub fn json_line(value: &impl Serialize) -> Result<()> {
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, value)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

/// 输出编号，一行一个（`-q`）。
pub fn ids<'a>(list: impl IntoIterator<Item = &'a str>) -> Result<()> {
    let mut out = std::io::stdout().lock();
    for id in list {
        writeln!(out, "{id}")?;
    }
    Ok(())
}

/// 对齐的表格：按显示宽度（中文占两格）对齐，列间两个空格。
pub struct Table {
    rows: Vec<Vec<String>>,
    /// 各列最宽多少格，超出的截断加「…」；0 是不限
    caps: Vec<usize>,
}

impl Table {
    pub fn new(headers: &[&str]) -> Table {
        Table {
            rows: vec![headers.iter().map(|h| h.to_string()).collect()],
            caps: vec![0; headers.len()],
        }
    }

    pub fn cap(mut self, column: usize, width: usize) -> Table {
        self.caps[column] = width;
        self
    }

    pub fn row(&mut self, cells: Vec<String>) {
        self.rows.push(cells);
    }

    pub fn is_empty(&self) -> bool {
        self.rows.len() <= 1
    }

    pub fn print(self) -> Result<()> {
        let rows: Vec<Vec<String>> = (self.rows.into_iter())
            .map(|row| {
                (row.into_iter().enumerate())
                    .map(|(i, cell)| {
                        let cell = cell.replace(['\n', '\r', '\t'], " ");
                        match self.caps.get(i).copied().unwrap_or(0) {
                            0 => cell,
                            cap => clip(&cell, cap),
                        }
                    })
                    .collect()
            })
            .collect();
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<usize> = (0..columns)
            .map(|i| {
                (rows.iter())
                    .filter_map(|row| row.get(i))
                    .map(|cell| cell.width())
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let mut out = std::io::stdout().lock();
        for row in &rows {
            let mut line = String::new();
            for (i, cell) in row.iter().enumerate() {
                line.push_str(cell);
                if i + 1 < row.len() {
                    line.push_str(&" ".repeat(widths[i] - cell.width() + 2));
                }
            }
            writeln!(out, "{}", line.trim_end())?;
        }
        Ok(())
    }
}

/// 截到最多 `cap` 格宽，截了的末尾加「…」。
pub fn clip(text: &str, cap: usize) -> String {
    if text.width() <= cap {
        return text.to_string();
    }
    let mut out = String::new();
    let mut width = 0;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0);
        if width + w + 1 > cap {
            break;
        }
        out.push(ch);
        width += w;
    }
    out.push('…');
    out
}

/// 「名称：值」一行一项，名称对齐。
pub fn fields(pairs: &[(&str, String)]) -> Result<()> {
    let width = pairs
        .iter()
        .map(|(name, _)| name.width())
        .max()
        .unwrap_or(0);
    let mut out = std::io::stdout().lock();
    for (name, value) in pairs {
        if value.is_empty() {
            continue;
        }
        let pad = " ".repeat(width - name.width());
        writeln!(out, "{name}{pad}  {value}")?;
    }
    Ok(())
}

/// 是、否。
pub fn yes_no(on: bool) -> String {
    match on {
        true => tr("是").into(),
        false => tr("否").into(),
    }
}

/// 现在（1970 年以来的秒数）。
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// 多久以前：刚刚、3 分钟前、2 小时前、5 天前。
pub fn ago(secs: u64) -> String {
    match secs {
        0..60 => tr("刚刚").into(),
        60..3600 => tf!("{n} 分钟前", n = secs / 60),
        3600..86400 => tf!("{n} 小时前", n = secs / 3600),
        _ => tf!("{n} 天前", n = secs / 86400),
    }
}

/// 多长时间：45 秒、12 分钟、3 小时 5 分、2 天 4 小时。
pub fn span(secs: u64) -> String {
    match secs {
        0..60 => tf!("{n} 秒", n = secs),
        60..3600 => tf!("{n} 分钟", n = secs / 60),
        3600..86400 => tf!("{h} 小时 {m} 分", h = secs / 3600, m = secs % 3600 / 60),
        _ => tf!("{d} 天 {h} 小时", d = secs / 86400, h = secs % 86400 / 3600),
    }
}

/// 本地时间 `2026-12-07 10:30`（按现在的时区）。
pub fn local(secs: u64) -> String {
    if secs == 0 {
        return String::new();
    }
    let offset = i64::from(crate::clock::now().clock.offset);
    wall(Wall::from_minutes((secs as i64).div_euclid(60) + offset))
}

pub fn wall(at: Wall) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        at.year, at.month, at.day, at.hour, at.minute
    )
}

/// RFC 3339 的 UTC 时刻（`--json` 里的时间）。
pub fn rfc3339(secs: u64) -> String {
    let at = Wall::from_minutes((secs / 60) as i64);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        at.year,
        at.month,
        at.day,
        at.hour,
        at.minute,
        secs % 60
    )
}

/// JSON 里 1970 年以来的秒数、毫秒数换成 RFC 3339（`fields` 是秒，`millis` 是毫秒），0 和空的不动。
pub fn times(value: &mut Value, secs: &[&str], millis: &[&str]) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    for (names, scale) in [(secs, 1), (millis, 1000)] {
        for name in names {
            if let Some(field) = object.get_mut(*name)
                && let Some(n) = field.as_u64().filter(|n| *n > 0)
            {
                *field = Value::String(rfc3339(n / scale));
            }
        }
    }
}

/// 字节数：512 B、3.2 KB、1.5 MB、2.0 GB。
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    match unit {
        0 => format!("{n} B"),
        _ => format!("{value:.1} {}", UNITS[unit]),
    }
}

/// 时间的写法：`10m`、`2h`、`3d`、`45s`（多久以前），`2026-12-07 09:00`、`2026-12-07`（本地时间），
/// 或 1970 年以来的秒数 → 1970 年以来的秒数。
pub fn parse_since(text: &str) -> Result<u64> {
    let text = text.trim();
    let bad = || usage(tf!("时间格式无效：{text}", text = text));
    let now = now();
    if let Some((number, unit)) = text
        .find(|c: char| !c.is_ascii_digit())
        .filter(|at| *at > 0)
        .map(|at| text.split_at(at))
    {
        let scale = match unit {
            "s" => Some(1),
            "m" => Some(60),
            "h" => Some(3600),
            "d" => Some(86400),
            _ => None,
        };
        if let (Some(scale), Ok(n)) = (scale, number.parse::<u64>()) {
            return Ok(now.saturating_sub(n * scale));
        }
    }
    if let Ok(secs) = text.parse::<u64>() {
        return Ok(secs);
    }
    let (date, time) = text.split_once([' ', 'T']).unwrap_or((text, "00:00"));
    let date = fr_core::schedule::Date::parse(date).ok_or_else(bad)?;
    let time = fr_core::schedule::Time::parse(time).ok_or_else(bad)?;
    let wall = Wall::new(date.year, date.month, date.day, time.hour, time.minute);
    let offset = i64::from(crate::clock::now().clock.offset);
    let minutes = wall.minutes() - offset;
    u64::try_from(minutes * 60).map_err(|_| bad())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 表格按显示宽度截断() {
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(clip("中文名字", 5), "中文…");
        assert_eq!(clip("短", 4), "短");
    }

    #[test]
    fn 时间写成_rfc3339() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_765_100_000), "2025-12-07T09:33:20Z");
        let mut value = serde_json::json!({ "ended": 1_765_100_000_u64, "at": 1_765_100_000_000_u64, "created": 0 });
        times(&mut value, &["ended", "created"], &["at"]);
        assert_eq!(value["ended"], "2025-12-07T09:33:20Z");
        assert_eq!(value["at"], "2025-12-07T09:33:20Z");
        assert_eq!(value["created"], 0);
    }

    #[test]
    fn 时间的几种写法() {
        let now = now();
        assert!(parse_since("10m").unwrap().abs_diff(now - 600) <= 2);
        assert!(parse_since("2h").unwrap().abs_diff(now - 7200) <= 2);
        assert_eq!(parse_since("1765100000").unwrap(), 1_765_100_000);
        assert!(parse_since("2026-12-07 09:00").is_ok());
        assert!(parse_since("2026-12-07").is_ok());
        assert!(parse_since("昨天").is_err());
    }

    #[test]
    fn 按编号或名字找() {
        let items = [
            ("t1", "build"),
            ("t2", "Build"),
            ("t3", "test"),
            ("t4", "test"),
        ];
        fn key<'a>(item: &'a (&'static str, &'static str)) -> (&'a str, &'a str) {
            (item.0, item.1)
        }
        assert_eq!(resolve(&items, "t3", "会话", key).unwrap().0, "t3");
        assert_eq!(resolve(&items, "build", "会话", key).unwrap().0, "t1");
        // 名字对不上大小写时不分大小写，再对不上就是重名
        let err = resolve(&items, "BUILD", "会话", key).unwrap_err();
        assert_eq!(exit_code(&err), USAGE);
        let err = resolve(&items, "test", "会话", key).unwrap_err();
        assert_eq!(exit_code(&err), USAGE);
        assert!(err.to_string().contains("t3") && err.to_string().contains("t4"));
        let err = resolve(&items, "nope", "会话", key).unwrap_err();
        assert_eq!(exit_code(&err), FAILED);
    }
}
