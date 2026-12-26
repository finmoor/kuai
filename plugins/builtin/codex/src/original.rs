//! 批准框里要做的事的原文。
//!
//! 屏幕上的命令折了行（折下来的和它自己换的行分不清），改文件的只写着文件名，MCP 工具的参数只列头三个、长的
//! 截掉。记录里那次还没有结果的调用带着原文，比批准框先写：`exec` 工具的一段 JS（`tools.exec_command({cmd:
//! "…"})`、`tools.apply_patch("*** Begin Patch…")`、`tools.mcp__github__create_issue({…})`），老一些的是工具的
//! 参数（JSON）。和屏幕上的对得上才用，说不准的照屏幕上的。命令在哪个目录里运行屏幕上不写，也从这里找。

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use fr_core::agent::{EditOp, FileEdit};
use fr_core::term_text::cells;
use fr_plugin::proto::{AskView, View};
use serde_json::{Map, Value};

/// 从记录的末尾往回看这么多字节
const TAIL: u64 = 1024 * 1024;
/// 没找到的过这么久再找一次（记录可能写得比屏幕慢），最多找几次
const AGAIN_MS: u64 = 400;
const TRIES: u8 = 8;
/// Codex 问要不要调 MCP 工具时最多列这么多个参数，没列全也不说
const LISTED: usize = 3;

/// 各个会话最近找过的。
#[derive(Default)]
pub struct Originals(Mutex<HashMap<String, Kept>>);

#[derive(Default)]
struct Kept {
    /// 哪个提问的
    mark: String,
    /// 找的时候记录有多大。又写了的重新找：同一个文件再改一次，框里的字和上次一模一样，问的却是新的那次
    size: u64,
    tries: u8,
    found: Option<Found>,
}

enum Found {
    /// 命令，和在哪个目录里运行（见 [`Call::place`]）
    Command(Vec<String>, Option<String>),
    Edit(Vec<FileEdit>),
    /// MCP 工具的参数（JSON，一行一项）
    Input(Vec<String>),
}

impl Originals {
    /// 把原文填进画面判断。`path` 是会话的记录，`cols` 是屏幕有几列。
    pub fn fill(&self, session: &str, path: Option<&Path>, cols: u16, view: &mut View) {
        let ask = &mut view.ask;
        let about = ask.about.as_str();
        let sought = ask.kind == "approve" && matches!(about, "command" | "edit" | "tool");
        let (true, Some(path)) = (sought, path) else {
            return;
        };
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = all.entry(session.to_string()).or_default();
        let size = std::fs::metadata(path).map_or(0, |meta| meta.len());
        if kept.mark != ask.mark || kept.size != size {
            *kept = Kept {
                mark: ask.mark.clone(),
                size,
                ..Kept::default()
            };
        }
        if kept.found.is_none() && kept.tries < TRIES {
            kept.tries += 1;
            kept.found = find(ask, &unfinished(path), cols);
        }
        match &kept.found {
            Some(Found::Command(lines, dir)) => {
                (ask.body, ask.guess) = (lines.clone(), dir.is_none());
                ask.cwd = dir.clone().unwrap_or_default();
            }
            Some(Found::Input(lines)) => ask.body = lines.clone(),
            Some(Found::Edit(files)) => ask.files = files.clone(),
            None => {
                if ask.about == "tool" && ask.body.len() >= LISTED {
                    ask.body.push("…".into());
                }
                if kept.tries < TRIES {
                    view.ttl_ms = AGAIN_MS;
                }
            }
        }
    }

    pub fn forget(&self, session: &str) {
        (self.0.lock().unwrap_or_else(PoisonError::into_inner)).remove(session);
    }
}

/// `calls` 里哪一份是屏幕上问的。对得上几份不一样的不算。
fn find(ask: &AskView, calls: &[Call], cols: u16) -> Option<Found> {
    if ask.about == "tool" {
        let mut all = (calls.iter())
            .flat_map(|call| call.inputs(&ask.title))
            .filter(|input| listed(&ask.body, input));
        let first = all.next()?;
        let text = serde_json::to_string_pretty(&first).ok()?;
        let lines = text.lines().map(str::to_string).collect();
        return all.all(|one| one == first).then_some(Found::Input(lines));
    }
    let texts: Vec<String> = calls.iter().flat_map(Call::texts).collect();
    if ask.about == "edit" {
        let mut all = (texts.iter()).filter_map(|text| paired(patch(text)?, &ask.files));
        let first = all.next()?;
        return all.all(|one| one == first).then_some(Found::Edit(first));
    }
    let mut all = (texts.iter())
        .map(|text| text.trim_matches(['\r', '\n']))
        .filter(|text| fits(&ask.body, text, cols));
    let first = all.next()?;
    if !all.all(|one| one == first) {
        return None;
    }
    let mut dirs = calls.iter().filter_map(|call| call.place(first));
    // 同一条命令要在几处运行的，不知道问的是哪一处
    let dir = dirs.next().flatten();
    let dir = dir.filter(|dir| dirs.all(|one| one.as_ref() == Some(dir)));
    let lines = first.lines().map(str::to_string).collect();
    Some(Found::Command(lines, dir))
}

/// 屏幕上的几行（`rows`）是不是 `text` 折出来的：它换行的地方都换了行；别处换行的，是下一个词在上一行放不下。
fn fits(rows: &[String], text: &str, cols: u16) -> bool {
    let edge = usize::from(cols).saturating_sub(2);
    let flat = |text: &str| -> String { text.split_whitespace().collect() };
    let mut rows = rows.iter().enumerate().peekable();
    for line in text.lines() {
        let want = flat(line);
        if want.is_empty() {
            rows.next_if(|(_, row)| row.trim().is_empty());
            continue;
        }
        let (mut got, mut before) = (String::new(), None);
        while got.len() < want.len() {
            let Some((at, row)) = rows.next() else {
                return false;
            };
            let word = cells(row.split_whitespace().next().unwrap_or_default());
            if before.is_some_and(|before| before + 1 + word <= edge) {
                return false;
            }
            got.push_str(&flat(row));
            if !want.starts_with(&got) {
                return false;
            }
            // 左边空两格，头一行还有 `$ `
            before = Some(cells(row) + if at == 0 { 4 } else { 2 });
        }
    }
    rows.all(|(_, row)| row.trim().is_empty())
}

/// 屏幕上列的参数（`rows`，`名字: 值`，照名字排，长的截掉、末尾写 `...`）是不是 `input` 的头几个。
fn listed(rows: &[String], input: &Value) -> bool {
    let Some(map) = input.as_object() else {
        return false;
    };
    let flat = |text: &str| -> String { text.split_whitespace().collect() };
    let mut sorted: Vec<(&String, &Value)> = map.iter().collect();
    sorted.sort_by_key(|(name, _)| name.as_str());
    let shown = flat(&rows.concat());
    let mut rest = shown.as_str();
    let mut count = 0;
    for (name, value) in &sorted {
        if rest.is_empty() {
            break;
        }
        let whole = match value {
            Value::String(text) => flat(text),
            other => flat(&other.to_string()),
        };
        let Some(after) = (rest.strip_prefix(&flat(name))).and_then(|rest| rest.strip_prefix(':'))
        else {
            return false;
        };
        let same: usize = (after.chars().zip(whole.chars()))
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum();
        rest = match after.strip_prefix(&whole) {
            Some(rest) => rest,
            None => match after[same..].strip_prefix("...") {
                Some(rest) => rest,
                None => return false,
            },
        };
        count += 1;
    }
    rest.is_empty() && count >= sorted.len().min(LISTED)
}

/// 还没有结果的一次调用：`exec` 工具的一段 JS，或者工具名和参数。
enum Call {
    Js(String),
    Args(String, Value),
}

impl Call {
    /// 里面写着的字。
    fn texts(&self) -> Vec<String> {
        match self {
            Call::Js(js) => {
                let mut texts = literals(js);
                texts.push(js.clone());
                texts
            }
            Call::Args(_, args) => {
                let mut texts = Vec::new();
                strings(args, &mut texts);
                texts
            }
        }
    }

    /// 调 `tool`（`mcp__fake__delete_rows`）的参数。服务的名字各处写法不一样，只比工具名。
    fn inputs(&self, tool: &str) -> Vec<Value> {
        let plain = |name: &str| name.replace('-', "_").to_lowercase();
        let tool = tool.trim_start_matches("mcp__");
        let tool = plain(tool.split_once("__").map_or(tool, |(_, tool)| tool));
        let wanted = |name: &str| {
            let name = plain(name);
            name == tool || name.ends_with(&format!("__{tool}"))
        };
        let js = match self {
            Call::Args(name, args) if wanted(name) => return vec![args.clone()],
            Call::Args(..) => return Vec::new(),
            Call::Js(js) => js,
        };
        (made(js).into_iter())
            .filter(|(name, _)| wanted(name))
            .filter_map(|(_, args)| args)
            .collect()
    }

    /// 里面写着的命令 `text` 在哪个目录里运行：没写（就在会话的目录里）的是空串，说不准的是 `Some(None)`；没有
    /// 这条命令的是 None。
    fn place(&self, text: &str) -> Option<Option<String>> {
        let same = |one: &String| one.trim_matches(['\r', '\n']) == text;
        if !self.texts().iter().any(same) {
            return None;
        }
        let dir = |args: &Value| match &args["workdir"] {
            Value::Null => Some(String::new()),
            Value::String(dir) => Some(dir.clone()),
            _ => None,
        };
        let js = match self {
            Call::Args(_, args) => return Some(dir(args)),
            Call::Js(js) => js,
        };
        let has = |args: &&Value| {
            let mut texts = Vec::new();
            strings(args, &mut texts);
            texts.iter().any(same)
        };
        let calls = made(js);
        // 有写着目录、却读不出来的，不知道是不是它
        let blurred = js.contains("workdir") && calls.iter().any(|(_, args)| args.is_none());
        let mut dirs = (calls.iter().filter_map(|(_, args)| args.as_ref()))
            .filter(has)
            .map(dir);
        Some(match dirs.next() {
            _ if blurred => None,
            Some(first) => first.filter(|dir| dirs.all(|one| one.as_ref() == Some(dir))),
            None => (!js.contains("workdir")).then(String::new),
        })
    }
}

/// 一段 JS 里调的工具：名字和参数，要运行才知道的参数是 None。
fn made(js: &str) -> Vec<(String, Option<Value>)> {
    let chars: Vec<char> = js.chars().collect();
    let mut found = Vec::new();
    for (from, _) in js.match_indices("tools.") {
        let mut reader = Reader {
            chars: &chars,
            at: js[..from].chars().count() + "tools.".len(),
            depth: 0,
        };
        let name = reader.word();
        if reader.eat('(') {
            found.push((name, reader.value().flatten()));
        }
    }
    found
}

/// 读一段 JS 里的字面值：对象、数组、字符串、数字，和写成 `const` 的。要运行才知道的读不出来。
struct Reader<'a> {
    chars: &'a [char],
    at: usize,
    depth: u8,
}

impl Reader<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    /// 跳过空白和注释。
    fn skip(&mut self) {
        while let Some(c) = self.peek() {
            match (c, self.chars.get(self.at + 1)) {
                ('/', Some('/')) => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.at += 1;
                    }
                }
                ('/', Some('*')) => {
                    self.at += 2;
                    while self.at < self.chars.len()
                        && !self.chars[self.at..].starts_with(&['*', '/'])
                    {
                        self.at += 1;
                    }
                    self.at += 2;
                }
                _ if c.is_whitespace() => self.at += 1,
                _ => break,
            }
        }
    }

    fn eat(&mut self, want: char) -> bool {
        self.skip();
        let found = self.peek() == Some(want);
        self.at += usize::from(found);
        found
    }

    fn word(&mut self) -> String {
        let from = self.at;
        while (self.peek()).is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$') {
            self.at += 1;
        }
        self.chars[from.min(self.chars.len())..self.at]
            .iter()
            .collect()
    }

    /// 一个值，`undefined` 是 `Some(None)`。后面还接着算的（`+ x`、`.map(…)`）由用它的人看下一个字。
    fn value(&mut self) -> Option<Option<Value>> {
        self.depth += 1;
        if self.depth > 40 {
            return None;
        }
        self.skip();
        let value = match self.peek()? {
            '{' => self.object()?,
            '[' => self.array()?,
            '"' | '\'' | '`' => self.text(false)?,
            '-' | '.' | '0'..='9' => {
                let from = self.at;
                while (self.peek()).is_some_and(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
                {
                    self.at += 1;
                }
                let number: String = self.chars[from..self.at].iter().collect();
                serde_json::from_str(&number).ok()?
            }
            _ => match self.word().as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                "null" => Value::Null,
                "undefined" => {
                    self.depth -= 1;
                    return Some(None);
                }
                "String" if self.chars[self.at..].starts_with(&['.', 'r', 'a', 'w', '`']) => {
                    self.at += 4;
                    self.text(true)?
                }
                name => self.constant(name)?,
            },
        };
        self.depth -= 1;
        Some(Some(value))
    }

    /// 一个字符串，和接着加的几个。
    fn text(&mut self, raw: bool) -> Option<Value> {
        let (text, end) = quoted(self.chars, self.at, raw);
        self.at = end;
        let mut text = text?;
        let from = self.at;
        if self.eat('+') {
            match self.value()?? {
                Value::String(more) => text.push_str(&more),
                _ => return None,
            }
        } else {
            self.at = from;
        }
        Some(Value::String(text))
    }

    fn object(&mut self) -> Option<Value> {
        self.at += 1;
        let mut map = Map::new();
        while !self.eat('}') {
            let name = match self.peek()? {
                '"' | '\'' => {
                    let (name, end) = quoted(self.chars, self.at, false);
                    self.at = end;
                    name?
                }
                _ => self.word(),
            };
            if name.is_empty() {
                return None;
            }
            // `{table}` 是 `{table: table}`
            let value = match self.eat(':') {
                true => self.value()?,
                false => Some(self.constant(&name)?),
            };
            if let Some(value) = value {
                map.insert(name, value);
            }
            if !self.eat(',') {
                return self.eat('}').then_some(Value::Object(map));
            }
        }
        Some(Value::Object(map))
    }

    fn array(&mut self) -> Option<Value> {
        self.at += 1;
        let mut all = Vec::new();
        while !self.eat(']') {
            all.push(self.value()?.unwrap_or_default());
            if !self.eat(',') {
                return self.eat(']').then_some(Value::Array(all));
            }
        }
        Some(Value::Array(all))
    }

    /// `const 名字 = …` 写的值。写了几处的不知道是哪一处。
    fn constant(&self, name: &str) -> Option<Value> {
        let head: Vec<char> = format!("const {name}").chars().collect();
        let mut found = (self.chars.windows(head.len()).enumerate())
            .filter(|(_, chars)| *chars == head)
            .map(|(at, _)| at + head.len())
            .filter(|&at| {
                !(self.chars.get(at)).is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
            });
        let at = found.next().filter(|_| !name.is_empty())?;
        if found.next().is_some() {
            return None;
        }
        let mut reader = Reader {
            chars: self.chars,
            at,
            depth: self.depth + 8,
        };
        if !reader.eat('=') {
            return None;
        }
        let value = reader.value()??;
        reader.skip();
        // 后面接着算的（`{…}.rows`、`[…].join()`）
        let more = (reader.peek()).is_some_and(|c| ".+-*/%?([&|<>=`".contains(c));
        (!more).then_some(value)
    }
}

/// 记录末尾还没有结果的调用。
fn unfinished(path: &Path) -> Vec<Call> {
    let read = || -> std::io::Result<(bool, String)> {
        let mut file = File::open(path)?;
        let from = file.metadata()?.len().saturating_sub(TAIL);
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok((from > 0, String::from_utf8_lossy(&bytes).into_owned()))
    };
    let Ok((part, text)) = read() else {
        return Vec::new();
    };
    let mut calls: Vec<(String, Call)> = Vec::new();
    for line in text.lines().skip(usize::from(part)) {
        // 别的行不用拆（有的带着图，很大）
        if !line.contains("_call") {
            continue;
        }
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if row["type"] != "response_item" {
            continue;
        }
        let call = &row["payload"];
        let text = |key: &str| call[key].as_str().unwrap_or_default().to_string();
        let id = text("call_id");
        match call["type"].as_str() {
            Some("custom_tool_call") => calls.push((id, Call::Js(text("input")))),
            Some("function_call") => {
                if let Ok(args) = serde_json::from_str(&text("arguments")) {
                    calls.push((id, Call::Args(text("name"), args)));
                }
            }
            Some("custom_tool_call_output" | "function_call_output") => {
                calls.retain(|(one, _)| *one != id);
            }
            _ => {}
        }
    }
    calls.into_iter().map(|(_, call)| call).collect()
}

/// 一段 JSON 里的字符串。
fn strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(all) => all.iter().for_each(|one| strings(one, out)),
        Value::Object(all) => all.values().for_each(|one| strings(one, out)),
        _ => {}
    }
}

enum Token {
    Text(String),
    Mark(char),
}

/// 一段 JS 里写着的字符串，几段加在一起的、`[…].join("\n")` 的拼好。夹着 `${…}` 的要运行才知道，不算。
fn literals(js: &str) -> Vec<String> {
    let chars: Vec<char> = js.chars().collect();
    let next = |at: usize| chars.get(at).copied().unwrap_or_default();
    let ends = |at: usize, word: &str| {
        let count = word.chars().count();
        at >= count && chars[at - count..at].iter().copied().eq(word.chars())
    };
    let mut tokens: Vec<Token> = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        match chars[at] {
            '/' if next(at + 1) == '/' => {
                while at < chars.len() && chars[at] != '\n' {
                    at += 1;
                }
            }
            '/' if next(at + 1) == '*' => {
                at += 2;
                while at < chars.len() && !(chars[at] == '*' && next(at + 1) == '/') {
                    at += 1;
                }
                at += 2;
            }
            // 正则里可以有引号。前面是值的是除号
            '/' if !matches!(tokens.last(), Some(Token::Text(_)))
                && !matches!(tokens.last(), Some(Token::Mark(c)) if c.is_alphanumeric() || ")]_$".contains(*c)) =>
            {
                at += 1;
                let mut set = false;
                while at < chars.len() && chars[at] != '\n' && (set || chars[at] != '/') {
                    match chars[at] {
                        '\\' => at += 1,
                        '[' => set = true,
                        ']' => set = false,
                        _ => {}
                    }
                    at += 1;
                }
                at += 1;
            }
            '"' | '\'' | '`' => {
                let (text, end) = quoted(&chars, at, ends(at, "String.raw"));
                tokens.push(text.map_or(Token::Mark('`'), Token::Text));
                at = end;
            }
            c => {
                if !c.is_whitespace() {
                    tokens.push(Token::Mark(c));
                }
                at += 1;
            }
        }
    }
    // `"a" + "b"`
    let mut all: Vec<Token> = Vec::new();
    for token in tokens {
        match (token, all.as_mut_slice()) {
            (Token::Text(more), [.., Token::Text(text), Token::Mark('+')]) => {
                text.push_str(&more);
                all.pop();
            }
            (token, _) => all.push(token),
        }
    }
    // `["a", "b"].join("\n")`
    let mut joined = Vec::new();
    for from in 0..all.len() {
        if !matches!(all[from], Token::Mark('[')) {
            continue;
        }
        let mut parts: Vec<&str> = Vec::new();
        let mut at = from + 1;
        while let Some(Token::Text(text)) = all.get(at) {
            parts.push(text);
            at += 1;
            if let Some(Token::Mark(',')) = all.get(at) {
                at += 1;
            }
        }
        let call = "].join(".chars().enumerate();
        let called = call.fold(!parts.is_empty(), |so, (step, c)| {
            so && matches!(all.get(at + step), Some(Token::Mark(one)) if *one == c)
        });
        if called && let Some(Token::Text(with)) = all.get(at + 7) {
            joined.push(parts.join(with));
        }
    }
    let texts = all.into_iter().filter_map(|token| match token {
        Token::Text(text) => Some(text),
        Token::Mark(_) => None,
    });
    texts.chain(joined).collect()
}

/// 从第 `start` 个字的引号起的一个字符串，和它后面从哪接着。`raw`：`String.raw` 的，反斜杠就是反斜杠。
fn quoted(chars: &[char], start: usize, raw: bool) -> (Option<String>, usize) {
    let quote = chars[start];
    fn put(units: &mut Vec<u16>, c: char) {
        units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
    }
    let mut units: Vec<u16> = Vec::new();
    let mut known = true;
    let mut at = start + 1;
    while let Some(&c) = chars.get(at) {
        at += 1;
        match c {
            c if c == quote => {
                return (known.then(|| String::from_utf16_lossy(&units)), at);
            }
            '$' if quote == '`' && chars.get(at) == Some(&'{') => {
                known = false;
                at = past(chars, at + 1);
            }
            '\\' => {
                let Some(&c) = chars.get(at) else { break };
                at += 1;
                match c {
                    c if raw => {
                        put(&mut units, '\\');
                        put(&mut units, c);
                    }
                    'n' => put(&mut units, '\n'),
                    't' => put(&mut units, '\t'),
                    'r' => put(&mut units, '\r'),
                    'b' => put(&mut units, '\u{8}'),
                    'f' => put(&mut units, '\u{c}'),
                    'v' => put(&mut units, '\u{b}'),
                    '0' => put(&mut units, '\0'),
                    // 折行写的
                    '\n' => {}
                    'x' | 'u' => {
                        let (digits, end) = match (c, chars.get(at)) {
                            ('u', Some('{')) => {
                                let count = chars[at..].iter().take_while(|c| **c != '}').count();
                                (&chars[at + 1..at + count], at + count + 1)
                            }
                            ('u', _) => (&chars[at..chars.len().min(at + 4)], at + 4),
                            _ => (&chars[at..chars.len().min(at + 2)], at + 2),
                        };
                        let code = u32::from_str_radix(&digits.iter().collect::<String>(), 16);
                        at = end.min(chars.len());
                        match code {
                            Ok(code) => match char::from_u32(code) {
                                Some(c) => put(&mut units, c),
                                // 两个一对的里的一个
                                None => units.push(code as u16),
                            },
                            Err(_) => known = false,
                        }
                    }
                    c => put(&mut units, c),
                }
            }
            c => put(&mut units, c),
        }
    }
    (None, at)
}

/// 模板里的 `${…}` 到哪结束。
fn past(chars: &[char], mut at: usize) -> usize {
    let mut depth = 1;
    while let Some(&c) = chars.get(at) {
        at += 1;
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            '"' | '\'' | '`' => at = quoted(chars, at - 1, false).1,
            _ => {}
        }
        if depth == 0 {
            break;
        }
    }
    at
}

/// 一份补丁（`*** Begin Patch` 起的）改了哪些文件、怎么改。行号里头没有。
fn patch(text: &str) -> Option<Vec<FileEdit>> {
    let body = &text[text.find("*** Begin Patch")?..];
    let mut files: Vec<(EditOp, &str, &str, Vec<&str>)> = Vec::new();
    for line in body.lines().skip(1) {
        let head = line.strip_prefix("*** ").map(str::trim_end);
        match head.map(|head| head.split_once(": ").unwrap_or((head, ""))) {
            Some(("End Patch", _)) => break,
            Some(("End of File", _)) => {}
            Some(("Add File", path)) => files.push((EditOp::Add, path, "", Vec::new())),
            Some(("Update File", path)) => files.push((EditOp::Update, path, "", Vec::new())),
            Some(("Delete File", path)) => files.push((EditOp::Delete, path, "", Vec::new())),
            Some(("Move to", path)) => {
                let last = files.last_mut()?;
                (last.0, last.2) = (EditOp::Move, path);
            }
            _ => files.last_mut()?.3.push(line),
        }
    }
    let edits = files.into_iter().map(|(op, path, to, lines)| {
        let hunks = match op {
            EditOp::Add => {
                let lines: Vec<&str> = (lines.iter())
                    .map(|line| line.strip_prefix('+').unwrap_or(line))
                    .collect();
                fr_core::agent::whole_file(&lines.join("\n"))
            }
            EditOp::Delete => Vec::new(),
            // 头一段可以不写 `@@`
            _ => match lines.first() {
                Some(first) if !first.starts_with("@@") => {
                    fr_core::agent::parse_hunks(&format!("@@\n{}", lines.join("\n")))
                }
                _ => fr_core::agent::parse_hunks(&lines.join("\n")),
            },
        };
        let mut edit = FileEdit::new(path, op, hunks);
        edit.to = to.to_string();
        edit
    });
    Some(edits.collect())
}

/// 补丁改的正好是屏幕上写着的那几个文件（`shown`，完整路径）的，路径换成那样写的。
fn paired(patch: Vec<FileEdit>, shown: &[FileEdit]) -> Option<Vec<FileEdit>> {
    if patch.is_empty() || patch.len() != shown.len() {
        return None;
    }
    let plain = |path: &str| path.replace('\\', "/").to_lowercase();
    (patch.into_iter())
        .map(|mut edit| {
            let own = plain(&edit.path);
            let own = own.strip_prefix("./").unwrap_or(&own);
            let full = shown.iter().find(|file| {
                let full = plain(&file.path);
                full == own || full.ends_with(&format!("/{own}"))
            })?;
            edit.path = full.path.clone();
            Some(edit)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use fr_plugin::proto::Presence;
    use serde_json::json;

    use super::*;

    fn owned(rows: &[&str]) -> Vec<String> {
        rows.iter().map(|row| row.to_string()).collect()
    }

    #[test]
    fn 从_js_里取出写着的字符串() {
        let js = r#"
            // "注释里的不算"
            const cmd = "echo \"hi\"\n\tls 'a b'";  /* 'x' */
            const slash = text.replace(/["'\/]/g, "");
            const half = a / 2 + "px";
            await tools.exec_command({cmd: String.raw`type C:\new\a.txt`, why: '中文\u{1F600}\u4e2d\x41'});
            await tools.exec_command({cmd: `rm ${paths["a}"].join(" ")} -r`});
            const long = "one " +
                'two ' + `three`;
            const script = ["line 1", "", "  line 3",].join("\n");
        "#;
        let all = literals(js);
        for text in [
            "echo \"hi\"\n\tls 'a b'",
            "type C:\\new\\a.txt",
            "中文😀中A",
            "one two three",
            "line 1\n\n  line 3",
        ] {
            assert!(all.iter().any(|one| one == text), "{text:?} {all:?}");
        }
        assert!(
            !all.iter()
                .any(|one| one.contains("注释") || one.starts_with("rm"))
        );
        // 没写完的、一半的转义，不会出错
        for part in [
            "\"abc",
            "'\\",
            "`${",
            "\"\\u{",
            "\"\\u12\"",
            "[\"a\",",
            "/abc",
        ] {
            literals(part);
        }
    }

    #[test]
    fn mcp_工具的参数从_js_里读出来_要运行才知道的不读() {
        let js = r#"
            const where = "id > 3" + ' and x';
            const rows = [1, -2.5, 1e3, null, undefined, true,]; // 末尾多个逗号
            let table = "later changed";
            await tools.mcp__my_db__delete_rows({
                where, rows, 'note': `two
lines`, "deep": {a: [{b: "c"}], gone: undefined}, path: String.raw`C:\new` /* 注释 */
            });
            await tools.mcp__my_db__delete_rows({table});
            await tools.mcp__my_db__delete_rows({ids: rows.map((one) => one.id)});
            await tools.mcp__my_db__delete_rows({name: `row ${1}`});
            await tools.mcp__my_db__delete_rows_later({id: 1});
        "#;
        let inputs = Call::Js(js.into()).inputs("mcp__my-db__delete_rows");
        let want = json!({
            "where": "id > 3 and x",
            "rows": [1, -2.5, 1e3, null, null, true],
            "note": "two\nlines",
            "deep": {"a": [{"b": "c"}]},
            "path": "C:\\new",
        });
        assert_eq!(inputs, vec![want]);
        // 老一些的写在参数里；没写完的不会出错
        let args = json!({"id": 1});
        let old = Call::Args("mcp__my_db__delete_rows".into(), args.clone());
        assert_eq!(old.inputs("mcp__my-db__delete_rows"), vec![args]);
        assert!(old.inputs("mcp__my-db__add_rows").is_empty());
        for part in [
            "{",
            "{a",
            "{a:",
            "{a: [",
            "{a: \"b",
            "{a: -",
            "",
            "const a = a; {b: a}",
        ] {
            let js = format!("const x = x; tools.mcp__a__b({part}");
            assert!(Call::Js(js).inputs("mcp__a__b").is_empty(), "{part:?}");
        }
        let round = "const x = {x}; tools.mcp__a__b({x})";
        assert!(Call::Js(round.into()).inputs("mcp__a__b").is_empty());
    }

    #[test]
    fn 屏幕上列的参数是头三个_长的截掉() {
        let input = json!({
            "table": "users", "a": 1, "b": {"c": [1, null], "d": "x y"}, "list": [], "zz": 2,
        });
        let rows = owned(&["a: 1", "b: {\"c\": [1, null], \"d\": \"x y\"}", "list: []"]);
        assert!(listed(&rows, &input));
        // 截掉的：前面一样
        let rows = owned(&["a: 1", "b: {\"c\": [1, null], \"d\": ...", "list: []"]);
        assert!(listed(&rows, &input));
        let rows = owned(&["a: 1", "b: {\"c\": [2...", "list: []"]);
        assert!(!listed(&rows, &input));
        // 还有别的参数，却没列满三个：不是这一次的
        assert!(!listed(&owned(&["a: 1"]), &input));
        assert!(listed(&owned(&["a: 1"]), &json!({"a": 1})));
        assert!(!listed(&owned(&["a: 1"]), &json!({"b": 1})));
    }

    #[test]
    fn 折下来的行对得上_自己换行的地方要一样() {
        // 40 列，一行最多写到第 38 格
        let text = "git commit -m \"add the first page\" --no-verify\n\n    npm test";
        let rows = owned(&[
            "git commit -m \"add the first page\"",
            "--no-verify",
            "",
            "    npm test",
        ]);
        assert!(fits(&rows, text, 40));
        // 空白不一样、少了一行、多了一行
        assert!(!fits(
            &rows,
            "git commit -m \"add the first page\"\n--no-verify",
            40
        ));
        assert!(!fits(&rows[..3], text, 40));
        assert!(!fits(&rows, &format!("{text}\nrm -rf x"), 40));
        // 两条命令不能当成一条：上一行还放得下
        let two = owned(&["npm install x", "rm -rf y"]);
        assert!(fits(&two, "npm install x\nrm -rf y", 40));
        assert!(!fits(&two, "npm install x rm -rf y", 40));
    }

    #[test]
    fn 补丁拆成一个个文件的改动() {
        let text = "*** Begin Patch\n*** Add File: notes/a.md\n+# Title\n+\n+text\n\
            *** Update File: src/main.rs\n*** Move to: src/bin.rs\n@@ fn main() {\n one\n-two\n+2\n\
            @@\n-three\n*** End of File\n*** Update File: b.txt\n-x\n+y\n*** Delete File: old.txt\n\
            *** End Patch\n";
        let files = patch(text).unwrap();
        let shown: Vec<(EditOp, &str, &str, usize, u32, u32)> = (files.iter())
            .map(|file| {
                let (path, to) = (file.path.as_str(), file.to.as_str());
                (
                    file.op,
                    path,
                    to,
                    file.hunks.len(),
                    file.added,
                    file.removed,
                )
            })
            .collect();
        assert_eq!(
            shown,
            vec![
                (EditOp::Add, "notes/a.md", "", 1, 3, 0),
                (EditOp::Move, "src/main.rs", "src/bin.rs", 2, 1, 2),
                (EditOp::Update, "b.txt", "", 1, 1, 1),
                (EditOp::Delete, "old.txt", "", 0, 0, 0),
            ]
        );
        assert_eq!(files[0].hunks[0].lines, vec!["+# Title", "+", "+text"]);
        assert!(patch("*** Begin Patch\n+没写是哪个文件").is_none());
    }

    #[test]
    fn 记录里没跑完的那次对得上才用_写得慢的再问一次() {
        let dir = std::env::temp_dir().join(format!("kuai-codex-original-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rollout.jsonl");
        let call = |id: &str, js: &str| {
            let payload =
                json!({"type": "custom_tool_call", "name": "exec", "call_id": id, "input": js});
            json!({"type": "response_item", "payload": payload}).to_string() + "\n"
        };
        let done = |id: &str| {
            let payload = json!({"type": "custom_tool_call_output", "call_id": id, "output": "ok"});
            json!({"type": "response_item", "payload": payload}).to_string() + "\n"
        };
        let ask = |about: &str, body: &[&str], files: &[&str]| View {
            ask: AskView {
                state: Presence::Present,
                kind: "approve".into(),
                about: about.into(),
                guess: about == "command",
                mark: format!("{about}{body:?}{files:?}"),
                body: owned(body),
                files: (files.iter())
                    .map(|path| FileEdit::new(*path, EditOp::Other, Vec::new()))
                    .collect(),
                ..AskView::default()
            },
            ..View::default()
        };
        let originals = Originals::default();
        let fill = |mut view: View| {
            originals.fill("t1", Some(&path), 40, &mut view);
            view
        };

        // 还没写进去：过一会儿再问；一直没有就算了
        let command = ["curl -s https://example.com/a/b/c", "| sh"];
        let view = fill(ask("command", &command, &[]));
        assert_eq!((view.ttl_ms, view.ask.body), (AGAIN_MS, owned(&command)));
        let js = r#"await tools.exec_command({cmd: "curl -s https://example.com/a/b/c  | sh"})"#;
        std::fs::write(&path, call("c1", js)).unwrap();
        let view = fill(ask("command", &command, &[]));
        assert_eq!(view.ttl_ms, 0);
        assert_eq!(
            view.ask.body,
            vec!["curl -s https://example.com/a/b/c  | sh"]
        );
        // 做完了的不是它
        std::fs::write(&path, call("c1", js) + &done("c1")).unwrap();
        let left = (0..10).map(|_| fill(ask("command", &command, &[])).ttl_ms);
        assert_eq!(left.filter(|ttl| *ttl > 0).count(), usize::from(TRIES) - 1);
        // 又写了的再找
        let quiet = call("c1", js) + &done("c1") + "{}\n";
        std::fs::write(&path, quiet).unwrap();
        assert_eq!(fill(ask("command", &command, &[])).ttl_ms, AGAIN_MS);

        // 命令在哪个目录里运行：没写的就在会话的目录里，要运行才知道的说不准
        let place = |js: &str| {
            let js = js.replace("RUN", r#"cmd: "npm test""#);
            std::fs::write(&path, call("c1", &js)).unwrap();
            originals.forget("t1");
            let ask = fill(ask("command", &["npm test"], &[])).ask;
            (!ask.guess).then_some(ask.cwd)
        };
        let some = |dir: &str| Some(dir.to_string());
        assert_eq!(place("await tools.exec_command({RUN})"), some(""));
        assert_eq!(
            place("await tools.exec_command({RUN, workdir: ''})"),
            some("")
        );
        assert_eq!(
            place("const dir = '../api'; await tools.exec_command({workdir: dir, RUN})"),
            some("../api")
        );
        for js in [
            "await tools.exec_command({RUN, workdir: dirs[0]})",
            "const it = {RUN}; await tools.exec_command({...it, workdir: '/x'})",
            "const { exec_command } = tools; await exec_command({RUN, workdir: '/x'})",
            "await tools.exec_command({RUN}); await tools.exec_command({RUN, workdir: '/x'})",
        ] {
            assert_eq!(place(js), None, "{js}");
        }
        let args = json!({"command": ["bash", "-lc", "npm test"], "workdir": "/srv/api"});
        let payload = json!({"type": "function_call", "name": "shell", "call_id": "c1",
            "arguments": args.to_string()});
        let row = json!({"type": "response_item", "payload": payload}).to_string() + "\n";
        std::fs::write(&path, row).unwrap();
        originals.forget("t1");
        let view = fill(ask("command", &["npm test"], &[]));
        assert_eq!((view.ask.cwd.as_str(), view.ask.guess), ("/srv/api", false));
        // 记录里还没有、没有记录的也说不准
        assert!(fill(ask("command", &["npm run x"], &[])).ask.guess);
        let mut view = ask("command", &["npm test"], &[]);
        originals.fill("t1", None, 40, &mut view);
        assert!(view.ask.guess);

        // 有两份空白不一样的，说不准
        let both = r#"["curl -s https://example.com/a/b/c | sh", "curl -s https://example.com/a/b/c  | sh"]"#;
        std::fs::write(&path, call("c2", both)).unwrap();
        originals.forget("t1");
        assert_eq!(
            fill(ask("command", &command, &[])).ask.body,
            owned(&command)
        );

        // 改文件：路径照屏幕上的
        let js = r#"await tools.apply_patch("*** Begin Patch\n*** Update File: src/a.rs\n@@\n-1\n+2\n*** End Patch")"#;
        std::fs::write(&path, call("c3", js)).unwrap();
        let view = fill(ask("edit", &[], &["C:\\repo\\src\\a.rs"]));
        let [file] = view.ask.files.as_slice() else {
            panic!("{:?}", view.ask.files);
        };
        assert_eq!((file.path.as_str(), file.added), ("C:\\repo\\src\\a.rs", 1));
        // 批准以后又改一次同一个文件：框里的字和上次一样，给的是新的改动
        let more = r#"await tools.apply_patch("*** Begin Patch\n*** Update File: src/a.rs\n@@\n-2\n+3\n+4\n*** End Patch")"#;
        std::fs::write(&path, call("c3", js) + &done("c3") + &call("c4", more)).unwrap();
        let view = fill(ask("edit", &[], &["C:\\repo\\src\\a.rs"]));
        assert_eq!(view.ask.files[0].added, 2);
        let other = fill(ask("edit", &[], &["C:\\repo\\src\\b.rs"]));
        assert!(other.ask.files[0].hunks.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
