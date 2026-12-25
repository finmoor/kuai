//! 输出和交互：表格、JSON、时间的写法、确认、退出码、按名字找目标。

use std::fmt;
use std::io::{self, BufRead as _, IsTerminal as _, Read as _, Write};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::printable;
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

/// 没办成（退出码 1），不是接口回的错误：等超时了、程序等人确认。
pub fn failed(message: impl Into<String>) -> anyhow::Error {
    Fail {
        code: FAILED,
        message: message.into(),
    }
    .into()
}

/// 时长：`30s`、`10m`、`2h`，只写数是秒。
pub fn parse_span(text: &str) -> Result<std::time::Duration> {
    let text = text.trim();
    let bad = || usage(tf!("时长格式无效：{text}", text = text));
    let (number, scale) = match text.char_indices().last() {
        Some((at, 's')) => (&text[..at], 1),
        Some((at, 'm')) => (&text[..at], 60),
        Some((at, 'h')) => (&text[..at], 3600),
        _ => (text, 1),
    };
    let n: u64 = number.trim().parse().map_err(|_| bad())?;
    match n {
        0 => Err(bad()),
        n => Ok(std::time::Duration::from_secs(n.saturating_mul(scale))),
    }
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

/// 读完标准输入。Windows PowerShell 5.1 往程序的管道里写的开头带 UTF-8 的 BOM，去掉。
pub fn stdin_text() -> Result<String> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    Ok(match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_string(),
        None => text,
    })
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

/// 原样输出内容的命令（文件内容、终端画面）：`--json`、`-q` 用不上，报错，不悄悄不管。
pub fn raw_only(ctx: &Ctx) -> Result<()> {
    match ctx.json || ctx.quiet {
        true => Err(usage(tr("此命令原样输出内容，不支持 --json、-q"))),
        false => Ok(()),
    }
}

/// 危险操作前确认：先列出影响再问。不在终端里又没带 `--yes` 的不做。
pub fn confirm(ctx: &Ctx, impact: &[String], question: &str) -> Result<()> {
    if ctx.yes {
        return Ok(());
    }
    let mut err = std::io::stderr().lock();
    // 一项一行：别人写的名称里有换行，也不能多出一行来
    let one_line = |text: &String| printable::line(text);
    if !can_ask() {
        // 没人答也把影响列出来（没有要列的写要问的那句）：加 `--yes` 之前看得到。`--json` 的标准错误是给程序读的
        let asked = [question.to_string()];
        let shown = match impact.is_empty() {
            true => &asked[..],
            false => impact,
        };
        for line in shown.iter().filter(|_| !ctx.json).map(one_line) {
            let _ = writeln!(err, "{line}");
        }
        return Err(usage(tr("此操作需要确认。请使用 --yes。")));
    }
    // 经 `--host` 办在别的主机上：写明是哪台
    if let Some(host) = super::client::target() {
        let _ = writeln!(err, "{}", tf!("主机：{name}", name = host));
    }
    for line in impact.iter().map(one_line) {
        let _ = writeln!(err, "{line}");
    }
    let _ = write!(err, "{} [y/N] ", printable::line(question));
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
    targets_with(list, |line| line.trim())
}

/// 同 [`targets`]，但行首行尾的空格照留（文件名里可以有）：只去掉换行的 `\r`。删文件这类用。
pub fn targets_exact(list: Vec<String>) -> Result<Vec<String>> {
    targets_with(list, |line| line.strip_suffix('\r').unwrap_or(line))
}

fn targets_with(list: Vec<String>, clean: impl Fn(&str) -> &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for item in list {
        if item != "-" {
            out.push(item);
            continue;
        }
        for line in std::io::stdin().lock().lines() {
            let line = line?;
            let line = clean(line.trim_start_matches('\u{feff}'));
            if !line.trim().is_empty() {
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

/// 写一行给人看的（`outln!`、`errln!`）：里面多半有别人写的名称、说明，去掉会改屏幕的。自己要清屏、移光标，
/// 或要原样写出去的不走这里。
pub fn line(mut to: impl Write, text: fmt::Arguments<'_>) {
    let _ = writeln!(to, "{}", printable::text(&text.to_string()));
}

/// 标准输出。读它的是 PowerShell 时按控制台代码页写（见 [`Text`]）。
pub fn stdout() -> Text<Stdout> {
    Text::new(raw(), code_page::stdout())
}

/// 标准输出，原样写（文件内容、导出的文字）。
pub fn raw() -> Stdout {
    Stdout(io::stdout().lock())
}

/// 读的那头走了（`kuai … | head`）就安静退出，和别的命令行程序一样：再写没人看，持续输出的命令会一直
/// 留在那里。
pub struct Stdout(io::StdoutLock<'static>);

impl Stdout {
    fn heard<T>(done: io::Result<T>) -> io::Result<T> {
        if matches!(&done, Err(err) if err.kind() == io::ErrorKind::BrokenPipe) {
            std::process::exit(0);
        }
        done
    }
}

impl Write for Stdout {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Stdout::heard(self.0.write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        Stdout::heard(self.0.flush())
    }
}

/// 标准错误，同 [`stdout`]。
pub fn stderr() -> Text<io::StderrLock<'static>> {
    Text::new(io::stderr().lock(), code_page::stderr())
}

/// 写字的地方：PowerShell 按控制台代码页（`[Console]::OutputEncoding`）解码外部程序的输出，
/// 读的是它、代码页又不是 UTF-8 时转成那个代码页，不然中文全乱。
pub struct Text<W: Write> {
    inner: W,
    cp: Option<u32>,
    /// 末尾还没写完的字
    rest: Vec<u8>,
}

impl<W: Write> Text<W> {
    fn new(inner: W, cp: Option<u32>) -> Text<W> {
        Text {
            inner,
            cp,
            rest: Vec::new(),
        }
    }
}

impl<W: Write> Write for Text<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let Some(cp) = self.cp else {
            return self.inner.write(buf);
        };
        self.rest.extend_from_slice(buf);
        let bytes = std::mem::take(&mut self.rest);
        let mut at = 0;
        while at < bytes.len() {
            let (valid, bad) = match std::str::from_utf8(&bytes[at..]) {
                Ok(text) => (text.len(), None),
                Err(err) => (err.valid_up_to(), Some(err.error_len())),
            };
            let text = std::str::from_utf8(&bytes[at..at + valid]).unwrap_or_default();
            self.inner.write_all(&code_page::encode(cp, text))?;
            at += valid;
            match bad {
                None => {}
                // 不是 UTF-8 的原样写
                Some(Some(len)) => {
                    self.inner.write_all(&bytes[at..at + len])?;
                    at += len;
                }
                // 末尾的字不完整，等后面的
                Some(None) => {
                    self.rest = bytes[at..].to_vec();
                    break;
                }
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Write> Drop for Text<W> {
    fn drop(&mut self) {
        let _ = self.inner.write_all(&self.rest);
    }
}

/// 读标准输出（错误）的 PowerShell 用的代码页。不是它读、代码页是 UTF-8 的是 None。
#[cfg(windows)]
mod code_page {
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Globalization::{CP_UTF8, WC_NO_BEST_FIT_CHARS, WideCharToMultiByte};
    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType};
    use windows_sys::Win32::System::Console::{
        GetConsoleOutputCP, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE, STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;

    pub fn stdout() -> Option<u32> {
        static CP: OnceLock<Option<u32>> = OnceLock::new();
        *CP.get_or_init(|| reader_cp(STD_OUTPUT_HANDLE))
    }

    pub fn stderr() -> Option<u32> {
        static CP: OnceLock<Option<u32>> = OnceLock::new();
        *CP.get_or_init(|| reader_cp(STD_ERROR_HANDLE))
    }

    /// PowerShell 的 `|`、`$x = …`、`> 文件` 用的管道是它自己建、自己读的；它把自己的输出
    /// 直接交给我们时（脚本里的最后一条命令）读的是外面的程序，不转。
    fn reader_cp(which: STD_HANDLE) -> Option<u32> {
        // SAFETY: 只查询标准句柄，不关
        let handle = unsafe { GetStdHandle(which) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        // SAFETY: 同上
        if unsafe { GetFileType(handle) } != FILE_TYPE_PIPE {
            return None;
        }
        let mut pid = 0;
        // SAFETY: 同上；pid 是有效的指针
        if unsafe { GetNamedPipeServerProcessId(handle, &mut pid) } == 0 {
            return None;
        }
        let image = crate::term::process_image(pid)?;
        let name = std::path::Path::new(&image).file_name()?.to_str()?;
        if !["pwsh.exe", "powershell.exe"]
            .iter()
            .any(|shell| name.eq_ignore_ascii_case(shell))
        {
            return None;
        }
        // SAFETY: 无参数
        let cp = unsafe { GetConsoleOutputCP() };
        (cp != 0 && cp != CP_UTF8).then_some(cp)
    }

    /// 转成代码页 `cp`，没有的字写成 `?`。转不了的照原样。
    pub fn encode(cp: u32, text: &str) -> Vec<u8> {
        if text.is_ascii() {
            return text.as_bytes().to_vec();
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let convert = |flags, out: &mut [u8]| {
            // SAFETY: 两块缓冲区和它们的长度如实给了；out 为空时只问要多长
            unsafe {
                WideCharToMultiByte(
                    cp,
                    flags,
                    wide.as_ptr(),
                    wide.len() as i32,
                    if out.is_empty() {
                        std::ptr::null_mut()
                    } else {
                        out.as_mut_ptr()
                    },
                    out.len() as i32,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                )
            }
        };
        // 不「近似」：∕ 不能变成 /。有的代码页不认这个标志，再不带试一次
        for flags in [WC_NO_BEST_FIT_CHARS, 0] {
            let need = convert(flags, &mut []);
            if need > 0 {
                let mut out = vec![0; need as usize];
                if convert(flags, &mut out) == need {
                    return out;
                }
            }
        }
        text.as_bytes().to_vec()
    }
}

#[cfg(not(windows))]
mod code_page {
    pub fn stdout() -> Option<u32> {
        None
    }

    pub fn stderr() -> Option<u32> {
        None
    }

    pub fn encode(_cp: u32, text: &str) -> Vec<u8> {
        text.as_bytes().to_vec()
    }
}

/// JSON 写出去的样子：读的一方按别的代码页解码时只写 ASCII（别的字写成 `\uXXXX`），
/// `ConvertFrom-Json`、存成文件、交给 jq 都不乱。
pub fn json_text(text: String) -> String {
    match code_page::stdout() {
        Some(_) => ascii_json(&text),
        None => text,
    }
}

/// JSON 里只有字符串会有非 ASCII 的字，整段换成 `\uXXXX` 还是同一个 JSON。
fn ascii_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_ascii() {
            out.push(ch);
            continue;
        }
        let mut units = [0u16; 2];
        for unit in ch.encode_utf16(&mut units) {
            out.push_str(&format!("\\u{unit:04x}"));
        }
    }
    out
}

/// 输出 JSON（单个结果）。
pub fn json(value: &impl Serialize) -> Result<()> {
    let text = json_text(serde_json::to_string_pretty(value)?);
    writeln!(stdout(), "{text}")?;
    Ok(())
}

/// 输出一行 JSON（持续输出用 JSON Lines）。
pub fn json_line(value: &impl Serialize) -> Result<()> {
    let text = json_text(serde_json::to_string(value)?);
    let mut out = stdout();
    writeln!(out, "{text}")?;
    out.flush()?;
    Ok(())
}

/// 输出编号，一行一个（`-q`）。
pub fn ids<'a>(list: impl IntoIterator<Item = &'a str>) -> Result<()> {
    let mut out = stdout();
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
    /// 靠右的几列
    right: Vec<usize>,
}

impl Table {
    pub fn new(headers: &[&str]) -> Table {
        Table {
            rows: vec![headers.iter().map(|h| h.to_string()).collect()],
            caps: vec![0; headers.len()],
            right: Vec::new(),
        }
    }

    pub fn cap(mut self, column: usize, width: usize) -> Table {
        self.caps[column] = width;
        self
    }

    pub fn right(mut self, column: usize) -> Table {
        self.right.push(column);
        self
    }

    pub fn row(&mut self, cells: Vec<String>) {
        self.rows.push(cells);
    }

    pub fn is_empty(&self) -> bool {
        self.rows.len() <= 1
    }

    pub fn print(self) -> Result<()> {
        let mut out = stdout();
        for line in self.lines() {
            writeln!(out, "{line}")?;
        }
        Ok(())
    }

    /// 对齐好的几行。
    pub fn lines(self) -> Vec<String> {
        let rows: Vec<Vec<String>> = (self.rows.into_iter())
            .map(|row| {
                (row.into_iter().enumerate())
                    .map(|(i, cell)| {
                        let cell = printable::line(&cell);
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
        (rows.iter())
            .map(|row| {
                let mut line = String::new();
                for (i, cell) in row.iter().enumerate() {
                    let pad = " ".repeat(widths[i] - cell.width());
                    match self.right.contains(&i) {
                        true => line.extend([pad.as_str(), cell, "  "]),
                        false => line.extend([cell, pad.as_str(), "  "]),
                    }
                }
                line.trim_end().to_string()
            })
            .collect()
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
    let mut out = stdout();
    for (name, value) in pairs {
        if value.is_empty() {
            continue;
        }
        let pad = " ".repeat(width - name.width());
        writeln!(out, "{name}{pad}  {}", printable::text(value))?;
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

/// 同 [`rfc3339`]，带上毫秒。
pub fn rfc3339_millis(millis: u64) -> String {
    let text = rfc3339(millis / 1000);
    format!("{}.{:03}Z", text.trim_end_matches('Z'), millis % 1000)
}

/// JSON 里 1970 年以来的秒数、毫秒数换成 RFC 3339（`secs` 是秒，`millis` 是毫秒），0 和空的不动。里面的写成
/// 路径：`slept.at`，列表里每一项的写 `steps[].started`，按编号记着时刻的写 `recent{}`。
pub fn times(value: &mut Value, secs: &[&str], millis: &[&str]) {
    fn stamp(value: &mut Value, scale: u64) {
        if let Some(n) = value.as_u64().filter(|n| *n > 0) {
            *value = Value::String(rfc3339(n / scale));
        }
    }
    fn change(value: &mut Value, path: &str, scale: u64) {
        let (name, rest) = path.split_once('.').unwrap_or((path, ""));
        let (list, map) = (name.strip_suffix("[]"), name.strip_suffix("{}"));
        let Some(field) = value.get_mut(list.or(map).unwrap_or(name)) else {
            return;
        };
        if list.is_some() {
            for one in field.as_array_mut().into_iter().flatten() {
                change(one, rest, scale);
            }
        } else if map.is_some() {
            let map = field.as_object_mut().into_iter();
            map.flat_map(|map| map.values_mut())
                .for_each(|one| stamp(one, scale));
        } else if rest.is_empty() {
            stamp(field, scale);
        } else {
            change(field, rest, scale);
        }
    }
    for (paths, scale) in [(secs, 1), (millis, 1000)] {
        for path in paths {
            change(value, path, scale);
        }
    }
}

/// 要写进 `path`：已经有这个文件的先问要不要覆盖。
pub fn overwrite(ctx: &Ctx, path: &std::path::Path) -> Result<()> {
    match path.exists() {
        true => confirm(ctx, &[], &tf!("覆盖 {path}？", path = path.display())),
        false => Ok(()),
    }
}

/// 写在一行里、随时改写的进度：标准错误是终端时才写，丢掉时擦掉。
pub struct Moving {
    tty: bool,
    wrote: bool,
}

impl Moving {
    pub fn new() -> Moving {
        Moving {
            tty: std::io::stderr().is_terminal(),
            wrote: false,
        }
    }

    pub fn show(&mut self, text: &str) {
        if self.tty {
            self.wrote = true;
            self.write(text);
        }
    }

    fn write(&self, text: &str) {
        let mut err = std::io::stderr().lock();
        let _ = write!(err, "\r\x1b[K{text}");
        let _ = err.flush();
    }
}

impl Drop for Moving {
    fn drop(&mut self) {
        if self.wrote {
            self.write("");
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
    use serde_json::json;

    use super::*;

    #[test]
    fn 只写_ascii_的_json_还是同一个() {
        let value = serde_json::json!({ "name": "前端😀", "id": "t1" });
        let text = ascii_json(&serde_json::to_string_pretty(&value).unwrap());
        assert!(text.is_ascii());
        assert!(text.contains(r#""\u524d\u7aef\ud83d\ude00""#));
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), value);
    }

    #[test]
    fn 给人看的一行_去掉会改屏幕的() {
        let mut bytes = Vec::new();
        line(
            &mut bytes,
            format_args!("运行：evil\u{1b}[1A\r好 {}", "x\n\ty"),
        );
        assert_eq!(bytes, "运行：evil[1A好 x\n\ty\n".as_bytes());
    }

    #[cfg(windows)]
    #[test]
    fn 按代码页写() {
        let write = |cp, parts: &[&[u8]]| {
            let mut bytes = Vec::new();
            let mut text = Text::new(&mut bytes, Some(cp));
            for part in parts {
                text.write_all(part).unwrap();
            }
            drop(text);
            bytes
        };
        let gbk = b"\xc7\xb0\xb6\xcb ok\n".to_vec();
        assert_eq!(write(936, &["前端 ok\n".as_bytes()]), gbk);
        // 一个字拆在两次写里
        let utf8 = "前端 ok\n".as_bytes();
        assert_eq!(write(936, &[&utf8[..2], &utf8[2..]]), gbk);
        // 不是 UTF-8 的原样写
        assert_eq!(write(936, &[&b"a\xffb"[..]]), b"a\xffb");
        // 没有的字是 ?，也不「近似」成别的字
        let emoji = write(936, &["😀".as_bytes()]);
        assert!(!emoji.is_empty() && emoji.iter().all(|byte| *byte == b'?'));
        assert_eq!(write(437, &["a∕b".as_bytes()]), b"a?b");
        // 不转的原样
        let mut bytes = Vec::new();
        Text::new(&mut bytes, None)
            .write_all("前端".as_bytes())
            .unwrap();
        assert_eq!(bytes, "前端".as_bytes());
    }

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
        assert_eq!(
            rfc3339_millis(1_765_100_000_042),
            "2025-12-07T09:33:20.042Z"
        );
        let mut value = serde_json::json!({
            "at": 1_765_100_000_u64, "none": null, "zero": 0,
            "slept": { "at": 1_765_100_000_u64 },
            "steps": [{ "started": 1_765_100_000_u64 }, { "name": "x" }],
            "wait": { "since": 1_765_100_000_042_u64 },
        });
        let secs = [
            "at",
            "none",
            "zero",
            "gone.at",
            "slept.at",
            "steps[].started",
        ];
        times(&mut value, &secs, &["wait.since", "at.x"]);
        let at = "2025-12-07T09:33:20Z";
        assert_eq!(
            value,
            serde_json::json!({
                "at": at, "none": null, "zero": 0, "slept": { "at": at },
                "steps": [{ "started": at }, { "name": "x" }], "wait": { "since": at },
            })
        );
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
    fn 结构里的时刻换成_rfc_3339() {
        let mut value = json!({
            "at": 1_765_100_000, "none": 0, "slept": { "at": 1_765_100_000 },
            "steps": [{ "started": 1_765_100_000_500_u64 }, {}],
            "recent": { "a.b": 1_765_100_000 },
        });
        times(
            &mut value,
            &["at", "none", "slept.at", "recent{}", "gone.at"],
            &["steps[].started"],
        );
        let at = "2025-12-07T09:33:20Z";
        let want = json!({
            "at": at, "none": 0, "slept": { "at": at },
            "steps": [{ "started": at }, {}], "recent": { "a.b": at },
        });
        assert_eq!(value, want);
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
