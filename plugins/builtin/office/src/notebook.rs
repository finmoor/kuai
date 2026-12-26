//! 预览 Jupyter 笔记本：转成 Markdown。说明照原样，代码、输出各是一段代码块；图片只写一句「图片」。

#[cfg(test)]
mod tests;

use std::io::ErrorKind;
use std::path::Path;

use fr_core::preview::{Format, Preview};
use fr_plugin::proto::PreviewAsk;
use fr_plugin::rpc::{self, RpcError};
use fr_plugin::serve::{Agent, Reply, cancelled};
use serde_json::Value;

/// 比这大的不读：里面多半全是图。
const FILE_MAX: u64 = 100 * 1024 * 1024;
/// 放不下时一段至少给这么多，再多出来的从后面丢。
const EACH: usize = 8 * 1024;
/// 算大小时每段多算的：段与段之间的空行，和截短时补的围栏。
const AROUND: usize = 16;

/// 插件 `notebook`。
pub struct Notebook;

impl Agent for Notebook {
    fn preview_open(&self, ask: PreviewAsk) -> Reply<Preview> {
        convert(Path::new(&ask.path), ask.limit, ask.by.lang == "en")
    }
}

fn convert(path: &Path, limit: usize, english: bool) -> Reply<Preview> {
    if std::fs::metadata(path).map_err(unread)?.len() > FILE_MAX {
        return Err(RpcError::new(RpcError::TOO_BIG, "文件太大").en("The file is too large"));
    }
    let bytes = std::fs::read(path).map_err(unread)?;
    let text = String::from_utf8_lossy(&bytes);
    // 有的编辑器存的开头带一个 BOM
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let book = rpc::parse(text.as_bytes())
        .map_err(|_| RpcError::new(RpcError::BROKEN, "不是 JSON").en("Not a JSON file"))?;
    if book["worksheets"].is_array() {
        return Err(
            RpcError::other("旧格式的笔记本（nbformat 3），请先用 Jupyter 打开并另存")
                .en("An old notebook (nbformat 3). Open it in Jupyter and save it again"),
        );
    }
    let Some(cells) = book["cells"].as_array() else {
        return Err(
            RpcError::new(RpcError::BROKEN, "不是 Jupyter 笔记本").en("Not a Jupyter notebook")
        );
    };
    let mut page = Page {
        english,
        plain: false,
    };
    let info = &book["metadata"];
    let lang = [
        &info["language_info"]["name"],
        &info["kernelspec"]["language"],
    ];
    let lang = lang.into_iter().find_map(Value::as_str).unwrap_or("");
    let mut blocks = page.blocks(cells, lang)?;
    let cut = fit(&mut blocks, limit);
    Ok(Preview {
        format: Format::Markdown,
        text: blocks.join("\n\n"),
        cut,
        plain: page.plain,
        ..Preview::default()
    })
}

fn unread(err: std::io::Error) -> RpcError {
    // 32、33：Windows 上被别的程序锁着
    let locked = cfg!(windows) && matches!(err.raw_os_error(), Some(32 | 33));
    match err.kind() {
        ErrorKind::PermissionDenied => {
            RpcError::new(RpcError::DENIED, "没有读取权限").en("No permission to read it")
        }
        kind if locked || kind == ErrorKind::ResourceBusy => {
            RpcError::new(RpcError::BUSY, "文件正被其他程序占用")
                .en("Another program is using the file")
        }
        _ => RpcError::other(err.to_string()),
    }
}

/// 笔记本里的字：一整段，或一行一项。
fn joined(text: &Value) -> String {
    match text {
        Value::Array(lines) => lines.iter().map(plain).collect(),
        text => plain(text),
    }
}

fn plain(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        // 数字、真假，照理没有
        other => other.to_string(),
    }
}

/// 终端里打印的：去掉颜色和链接；进度条反复回到行首重写的，只留最后写的。
fn printed(text: &str) -> String {
    let clean = uncolored(text);
    let shown = |line: &str| {
        let line = line.trim_end_matches('\r');
        line[line.rfind('\r').map_or(0, |at| at + 1)..].to_string()
    };
    let lines: Vec<String> = clean.split('\n').map(shown).collect();
    lines.join("\n").trim_end_matches('\n').to_string()
}

/// 去掉颜色、挪光标、链接的那些。
fn uncolored(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\x1b') {
        let after = &rest[at + 1..];
        let length = escape(after.as_bytes());
        // 不认得的留着
        out.push_str(&rest[..at + usize::from(length.is_none())]);
        rest = &after[length.unwrap_or(0)..];
    }
    out + rest
}

/// ESC 后面的一串有多长：`[` 开头的（颜色、挪光标），`]` 开头的（链接、标题）。
fn escape(bytes: &[u8]) -> Option<usize> {
    let count = |from: usize, one: fn(&u8) -> bool| {
        let bytes = bytes[from..].iter();
        from + bytes.take_while(|byte| one(byte)).count()
    };
    match bytes.first()? {
        b'[' => {
            let at = count(1, |byte| matches!(byte, b'0'..=b'9' | b';' | b'?'));
            let at = count(at, |byte| matches!(byte, b' '..=b'/'));
            matches!(bytes.get(at), Some(b'@'..=b'~')).then_some(at + 1)
        }
        b']' => {
            let at = count(1, |byte| !matches!(byte, 7 | 0x1b));
            match bytes[at..] {
                [7, ..] => Some(at + 1),
                [0x1b, b'\\', ..] => Some(at + 2),
                _ => None,
            }
        }
        _ => None,
    }
}

/// 一段代码块：围栏比里面最长的一串反引号多一个。空的回空的。
fn fenced(lang: &str, text: &str) -> String {
    let code = text.trim_end_matches('\n');
    if code.trim().is_empty() {
        return String::new();
    }
    let runs = code.split(|ch| ch != '`').map(str::len);
    let fence = "`".repeat(runs.max().unwrap_or(0).max(2) + 1);
    format!("{fence}{lang}\n{code}\n{fence}")
}

/// 开头是不是 `start`，不分大小写。
fn starts(text: &str, start: &str) -> bool {
    (text.as_bytes().get(..start.len()))
        .is_some_and(|head| head.eq_ignore_ascii_case(start.as_bytes()))
}

fn wordy(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// `<` 开头的 `text` 是不是 `<name`，后面不接着别的字母。
fn tagged(text: &str, name: &str) -> bool {
    starts(&text[1..], name) && !(text.as_bytes().get(1 + name.len())).is_some_and(|b| wordy(*b))
}

/// 里面的 `<…>` 一个个交给 `to`，回了字的换成它，别的照原样。
fn tags(text: &str, mut to: impl FnMut(&str) -> Option<&'static str>) -> String {
    let mut out = String::with_capacity(text.len());
    // 写到哪了、从哪找起、最近的一个 `>` 后面
    let (mut from, mut at, mut end) = (0, 0, 0);
    while let Some(open) = text[at..].find('<').map(|found| at + found) {
        if end <= open {
            match text[open..].find('>') {
                Some(found) => end = open + found + 1,
                None => break,
            }
        }
        at = open + 1;
        if let Some(new) = to(&text[open..end]) {
            out.push_str(&text[from..open]);
            out.push_str(new);
            (from, at) = (end, end);
        }
    }
    out + &text[from..]
}

/// 去掉 `<style …>…</style>`、`<script …>…</script>`。
fn unscripted(text: &str) -> String {
    // `text[from..]` 里开头的标签到它的结尾
    let close = |from: usize, name: &str| {
        let inside = from + text[from..].find('>')? + 1;
        let mut ends = text[inside..].match_indices("</").filter_map(|(at, _)| {
            let after = &text[inside + at + 2..];
            let rest = starts(after, name).then(|| after[name.len()..].trim_start())?;
            rest.starts_with('>').then(|| text.len() - rest.len() + 1)
        });
        ends.next()
    };
    let mut names = vec!["style", "script"];
    let mut out = String::with_capacity(text.len());
    let (mut from, mut at) = (0, 0);
    while let Some(open) = text[at..].find('<').map(|found| at + found) {
        at = open + 1;
        let Some(which) = names.iter().position(|name| tagged(&text[open..], name)) else {
            continue;
        };
        match close(open, names[which]) {
            Some(end) => {
                out.push_str(&text[from..open]);
                (from, at) = (end, end);
            }
            // 这一个没有结尾，后面的也没有
            None => _ = names.remove(which),
        }
    }
    out + &text[from..]
}

/// `&amp;`、`&#33;` 这样的换成字；不认得的留着。
fn unescaped(text: &str) -> String {
    /// `&` 和 `;` 中间的
    fn one(name: &str) -> Option<char> {
        if let Some(number) = name.strip_prefix('#') {
            let hex = number.strip_prefix(['x', 'X']);
            let (digits, radix, most) = hex.map_or((number, 10, 7), |hex| (hex, 16, 6));
            let good = digits.len() <= most && digits.chars().all(|ch| ch.is_digit(radix));
            let code = u32::from_str_radix(digits, radix).ok().filter(|_| good)?;
            // 半个代理对没有字
            return (code <= 0x10ffff).then(|| char::from_u32(code).unwrap_or('\u{fffd}'));
        }
        Some(match &*name.to_ascii_lowercase() {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" => ' ',
            _ => return None,
        })
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        let after = &rest[at + 1..];
        let end = (after.bytes().take(9)).position(|byte| byte == b';');
        let found = end.and_then(|end| Some((one(&after[..end])?, end)));
        out.push_str(&rest[..at]);
        out.push(found.map_or('&', |(ch, _)| ch));
        rest = &after[found.map_or(0, |(_, end)| end + 1)..];
    }
    out + rest
}

/// 网页里的字。
fn told(html: &str) -> String {
    let text = tags(&unscripted(html), |tag| {
        const ENDS: [&str; 6] = ["</p>", "</div>", "</li>", "</tr>", "</table>", "</pre>"];
        let title = matches!(tag.as_bytes(), [_, b'/', b'h' | b'H', b'0'..=b'9', _]);
        let ends = title || ENDS.iter().any(|end| tag.eq_ignore_ascii_case(end));
        (ends || tagged(tag, "br")).then_some("\n")
    });
    let text = tags(&text, |tag| {
        let cell = tag.eq_ignore_ascii_case("</td>") || tag.eq_ignore_ascii_case("</th>");
        cell.then_some("  ")
    });
    let text = unescaped(&tags(&text, |_| Some("")));
    let lines: Vec<&str> = (text.split('\n').map(str::trim))
        .filter(|line| !line.is_empty())
        .collect();
    lines.join("\n")
}

/// 整张写在里面的图：附件、写在网址里的。
fn embedded(url: &str) -> bool {
    starts(url, "attachment:") || starts(url, "data:")
}

/// `![` 后面接着的是贴在里面的图的话，有多长：`说明](attachment:…)`。
fn image(rest: &str) -> Option<usize> {
    let mut label = rest.char_indices().take(1001);
    let (end, _) = label.find(|(_, ch)| *ch == ']')?;
    let url = rest[end + 1..].strip_prefix('(')?.trim_start();
    let url = url.strip_prefix('<').unwrap_or(url);
    let close = embedded(url).then(|| url.find(')'))??;
    Some(rest.len() - url.len() + close + 1)
}

/// `<img …>` 的 `src` 是不是贴在里面的图。
fn image_tag(tag: &str) -> bool {
    tag.match_indices('=').any(|(at, _)| {
        let name = tag[..at].trim_end().as_bytes();
        let Some((before, name)) = name.split_last_chunk::<3>() else {
            return false;
        };
        let url = tag[at + 1..].trim_start();
        name.eq_ignore_ascii_case(b"src")
            && before.last().is_some_and(|byte| !wordy(*byte))
            && embedded(url.strip_prefix(['"', '\'']).unwrap_or(url))
    })
}

/// 转一本时记着的。
struct Page {
    english: bool,
    /// 有没带出来的（图、样式）
    plain: bool,
}

impl Page {
    fn picture(&self) -> &'static str {
        if self.english {
            "*[Image]*"
        } else {
            "*[图片]*"
        }
    }

    /// 写着的 Markdown：贴在里面的图换成一句。
    fn written(&mut self, text: &str) -> String {
        let picture = self.picture();
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        // 再往后没有右括号的，写多少个 `![` 都不是图
        let last = text.rfind(')').unwrap_or(0);
        while let Some(at) = rest.find("![") {
            if text.len() - rest.len() + at >= last {
                break;
            }
            let after = &rest[at + 2..];
            match image(after) {
                Some(length) => {
                    self.plain = true;
                    out.push_str(&rest[..at]);
                    out.push_str(picture);
                    rest = &after[length..];
                }
                None => {
                    out.push_str(&rest[..at + 1]);
                    rest = &rest[at + 1..];
                }
            }
        }
        let text = out + rest;
        let mut out = String::new();
        let (mut from, mut at) = (0, 0);
        while let Some(open) = text[at..].find('<').map(|found| at + found) {
            at = open + 1;
            if !tagged(&text[open..], "img") {
                continue;
            }
            let Some(end) = text[open..].find('>') else {
                break;
            };
            // 不是的，中间别的 `<img` 也不会是
            at = open + end + 1;
            if image_tag(&text[open..at]) {
                self.plain = true;
                out.push_str(&text[from..open]);
                out.push_str(picture);
                from = at;
            }
        }
        out + &text[from..]
    }

    /// 一格代码的一份输出。
    fn output(&mut self, one: &Value) -> String {
        match one["output_type"].as_str() {
            Some("stream") => return fenced("", &printed(&joined(&one["text"]))),
            Some("error") => {
                let lines = one["traceback"].as_array();
                let lines: Vec<String> = lines.into_iter().flatten().map(plain).collect();
                let text = printed(&lines.join("\n"));
                let short = || format!("{}: {}", plain(&one["ename"]), plain(&one["evalue"]));
                let text = if text.is_empty() { short() } else { text };
                return fenced("", &text);
            }
            _ => {}
        }
        let data = &one["data"];
        let written = joined(&data["text/markdown"]);
        if !written.is_empty() {
            return closed(self.written(&written));
        }
        let kinds: Vec<&String> = data
            .as_object()
            .into_iter()
            .flatten()
            .map(|one| one.0)
            .collect();
        let any = |part: &str| kinds.iter().any(|kind| kind.contains(part));
        // 图旁边也带一句 text/plain（<Figure size 640x480 …>），没用
        let image = kinds.iter().any(|kind| kind.starts_with("image/"));
        if image || ["plotly", "vega", "bokeh"].into_iter().any(any) {
            self.plain = true;
            return self.picture().to_string();
        }
        let text = printed(&joined(&data["text/plain"]));
        // 只说了是个什么东西的，内容在网页里
        let html = joined(&data["text/html"]);
        if !html.is_empty() && (text.is_empty() || only_named(&text)) {
            self.plain = true;
            return fenced("", &told(&html));
        }
        if any("widget") {
            self.plain = true;
            let widget = match self.english {
                true => "*[Interactive widget]*",
                false => "*[交互控件]*",
            };
            return widget.to_string();
        }
        fenced("", &text)
    }

    /// 笔记本 → 一段段 Markdown。
    fn blocks(&mut self, cells: &[Value], lang: &str) -> Reply<Vec<String>> {
        let mut found = Vec::new();
        for cell in cells {
            if cancelled() {
                return Err(RpcError::cancelled());
            }
            let source = joined(&cell["source"]);
            match cell["cell_type"].as_str() {
                Some("markdown") => found.push(closed(self.written(&source))),
                Some("code") => {
                    if !source.trim().is_empty() {
                        let count = match &cell["execution_count"] {
                            Value::Null => " ".to_string(),
                            count => plain(count),
                        };
                        found.push(format!("`In [{count}]`\n\n{}", fenced(lang, &source)));
                    }
                    let outputs = cell["outputs"].as_array().into_iter().flatten();
                    found.extend(outputs.map(|one| self.output(one)));
                }
                _ => found.push(fenced("", &source)),
            }
        }
        found.retain(|block| !block.trim().is_empty());
        Ok(found)
    }
}

/// `<IPython.core.display.HTML object>` 这样，只说了是个什么东西。
fn only_named(text: &str) -> bool {
    let inside = text
        .strip_prefix('<')
        .and_then(|text| text.strip_suffix('>'));
    let Some((name, rest)) = inside.and_then(|inside| inside.split_once(' ')) else {
        return false;
    };
    let named = !name.is_empty() && name.bytes().all(|byte| wordy(byte) || byte == b'.');
    named && rest.starts_with("object") && !rest.contains('>')
}

/// 截到最多 `limit` 个字节，不截断字；代码块截在中间的补上围栏。
fn clip(block: &mut String, limit: usize) {
    if block.len() <= limit {
        return;
    }
    block.truncate(block.floor_char_boundary(limit));
    *block = closed(std::mem::take(block));
}

/// 代码块没收尾的补上围栏，不连累后面几段。缩进照开头那行：写在列表里的，顶格的围栏收不了它。
fn closed(mut block: String) -> String {
    let mut open = None;
    for line in block.split(['\n', '\r', '\u{2028}', '\u{2029}']) {
        let lead = line.trim_start_matches(' ');
        let mark = lead.chars().next().filter(|ch| matches!(ch, '`' | '~'));
        let run = mark.map_or(0, |mark| lead.len() - lead.trim_start_matches(mark).len());
        let indent = line.len() - lead.len();
        if run < 3 || indent > 3 {
            continue;
        }
        let (run, rest) = lead.split_at(run);
        match open {
            // 反引号的，后面不能再有反引号
            None if mark == Some('`') && rest.contains('`') => {}
            None => open = Some((run, indent)),
            // 收尾的那行只有围栏，不比开头的短
            Some((start, _)) if run.starts_with(start) && rest.trim().is_empty() => open = None,
            Some(_) => {}
        }
    }
    if let Some((start, indent)) = open {
        let end = format!("\n{}{start}", " ".repeat(indent));
        block.push_str(&end);
    }
    block
}

/// 一段最多给多少字节才都放得下：短的给全，剩下的长的平分。
fn share(sizes: &[usize], limit: usize) -> usize {
    let mut sorted = sizes.to_vec();
    sorted.sort_unstable();
    let mut left = limit;
    for (at, size) in sorted.iter().enumerate() {
        let each = left / (sorted.len() - at);
        if *size > each {
            return each;
        }
        left -= size;
    }
    usize::MAX
}

/// 放进 `limit` 个字节：太长的几段截短，还放不下的从后面丢。回有没有没给的。
fn fit(blocks: &mut Vec<String>, limit: usize) -> bool {
    let sizes: Vec<usize> = blocks.iter().map(|block| block.len() + AROUND).collect();
    let most = share(&sizes, limit).max(EACH.min(limit));
    let mut left = limit;
    for (at, size) in sizes.iter().enumerate() {
        let size = *size.min(&most);
        if size > left {
            blocks.truncate(at);
            return true;
        }
        clip(&mut blocks[at], size.saturating_sub(AROUND));
        left -= size;
    }
    sizes.iter().any(|size| *size > most)
}
