//! 读 YAML（Tabby 的 `config.yaml`）：块状的映射、列表，单双引号、`|` `>` 块文字，行内的 `[]`、`{}`
//! （一层）。锚点、标签、多文档不认。

use serde_json::{Map, Value};

struct Line {
    indent: usize,
    text: String,
}

pub fn parse(text: &str) -> Value {
    let mut lines: Vec<Line> = Vec::new();
    for raw in text.lines() {
        let body = strip_comment(raw);
        let trimmed = body.trim_end();
        if trimmed.trim().is_empty() || trimmed.starts_with("---") || trimmed.starts_with('%') {
            // 块文字里的空行要留着：交给后面按缩进收
            lines.push(Line {
                indent: usize::MAX,
                text: String::new(),
            });
            continue;
        }
        let indent = trimmed.len() - trimmed.trim_start().len();
        lines.push(Line {
            indent,
            text: trimmed.trim_start().to_string(),
        });
    }
    let mut at = 0;
    skip_blank(&lines, &mut at);
    match lines.get(at).map(|line| line.indent) {
        Some(indent) => block(&mut lines, &mut at, indent),
        None => Value::Null,
    }
}

fn skip_blank(lines: &[Line], at: &mut usize) {
    while lines.get(*at).is_some_and(|line| line.indent == usize::MAX) {
        *at += 1;
    }
}

/// 去掉注释：不在引号里、前面是空白的 `#` 起。
fn strip_comment(line: &str) -> &str {
    let (mut single, mut double, mut prev) = (false, false, ' ');
    for (at, c) in line.char_indices() {
        match c {
            '\'' if !double => single = !single,
            '"' if !single && prev != '\\' => double = !double,
            '#' if !single && !double && prev.is_whitespace() => return &line[..at],
            _ => {}
        }
        prev = c;
    }
    line
}

/// 从 `at` 起缩进为 `indent` 的一块。
fn block(lines: &mut [Line], at: &mut usize, indent: usize) -> Value {
    skip_blank(lines, at);
    match lines.get(*at) {
        Some(line)
            if line.indent == indent && (line.text == "-" || line.text.starts_with("- ")) =>
        {
            sequence(lines, at, indent)
        }
        Some(line) if line.indent == indent => mapping(lines, at, indent),
        _ => Value::Null,
    }
}

fn sequence(lines: &mut [Line], at: &mut usize, indent: usize) -> Value {
    let mut items = Vec::new();
    loop {
        skip_blank(lines, at);
        let Some(line) = lines.get(*at) else {
            break;
        };
        if line.indent != indent || !(line.text == "-" || line.text.starts_with("- ")) {
            break;
        }
        let rest = line.text[1..].trim_start().to_string();
        if rest.is_empty() {
            *at += 1;
            skip_blank(lines, at);
            let child = lines
                .get(*at)
                .map(|line| line.indent)
                .filter(|i| *i > indent);
            items.push(child.map_or(Value::Null, |child| block(lines, at, child)));
            continue;
        }
        // `- 键: 值` 是一个映射的头一行：当它缩进到内容那一列
        if key_value(&rest).is_some() {
            let column = indent + (line.text.len() - rest.len());
            lines[*at] = Line {
                indent: column,
                text: rest,
            };
            items.push(mapping(lines, at, column));
            continue;
        }
        *at += 1;
        items.push(scalar(&rest));
    }
    Value::Array(items)
}

fn mapping(lines: &mut [Line], at: &mut usize, indent: usize) -> Value {
    let mut map = Map::new();
    loop {
        skip_blank(lines, at);
        let Some(line) = lines.get(*at) else {
            break;
        };
        if line.indent != indent || line.text.starts_with("- ") || line.text == "-" {
            break;
        }
        let Some((key, value)) = key_value(&line.text) else {
            *at += 1;
            continue;
        };
        *at += 1;
        let value = match value.as_str() {
            "" => {
                skip_blank(lines, at);
                match lines.get(*at) {
                    Some(next) if next.indent > indent => {
                        let child = next.indent;
                        block(lines, at, child)
                    }
                    // `键:` 下面同一列的 `- …`
                    Some(next) if next.indent == indent && next.text.starts_with('-') => {
                        sequence(lines, at, indent)
                    }
                    _ => Value::Null,
                }
            }
            style if style.starts_with('|') || style.starts_with('>') => {
                Value::String(block_text(lines, at, indent, style))
            }
            text => scalar(text),
        };
        map.insert(key, value);
    }
    Value::Object(map)
}

/// `键: 值`、`键:`（键可以带引号）。
fn key_value(text: &str) -> Option<(String, String)> {
    let (key, rest) = match text.chars().next()? {
        quote @ ('\'' | '"') => {
            let end = text[1..].find(quote)? + 1;
            (unquote(&text[..=end]), &text[end + 1..])
        }
        _ => {
            let at = text
                .find(": ")
                .or_else(|| text.ends_with(':').then(|| text.len() - 1))?;
            (text[..at].trim().to_string(), &text[at..])
        }
    };
    let rest = rest.strip_prefix(':')?;
    if !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    Some((key, rest.trim().to_string()))
}

/// `|`、`>` 开头的块文字：比键缩进多的各行。
fn block_text(lines: &[Line], at: &mut usize, indent: usize, style: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    while let Some(line) = lines.get(*at) {
        if line.indent != usize::MAX && line.indent <= indent {
            break;
        }
        parts.push(line.text.clone());
        *at += 1;
    }
    while parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    let joined = match style.starts_with('>') {
        true => parts.join(" "),
        false => parts.join("\n"),
    };
    match style.contains('-') {
        true => joined,
        false => format!("{joined}\n"),
    }
}

fn unquote(text: &str) -> String {
    if let Some(inner) = text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        return inner.replace("''", "'");
    }
    if let Some(inner) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => {}
            }
        }
        return out;
    }
    text.to_string()
}

fn scalar(text: &str) -> Value {
    let text = text.trim();
    if text.starts_with(['\'', '"']) {
        return Value::String(unquote(text));
    }
    if let Some(inner) = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        let items = inner
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty());
        return Value::Array(items.map(scalar).collect());
    }
    if let Some(inner) = text.strip_prefix('{').and_then(|t| t.strip_suffix('}')) {
        let pairs = inner.split(',').filter_map(|pair| key_value(pair.trim()));
        return Value::Object(pairs.map(|(key, value)| (key, scalar(&value))).collect());
    }
    match text {
        "" | "~" | "null" => Value::Null,
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => match text.parse::<i64>() {
            Ok(n) => Value::from(n),
            Err(_) => Value::String(text.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn 读块状的映射和列表() {
        let text = "\
version: 7
profiles:
  - type: ssh
    name: 'web # 1'
    options:
      host: 198.51.100.7
      port: 2222
      user: \"ops\"
      privateKeys:
        - file:///C:/keys/id_ed25519
      forwardedPorts: []
    group: g1 # 注释
  - type: local
    name: shell
groups:
- id: g1
  name: 生产
note: |-
  第一行

  第三行
empty:
";
        assert_eq!(
            super::parse(text),
            json!({
                "version": 7,
                "profiles": [
                    {"type": "ssh", "name": "web # 1",
                     "options": {"host": "198.51.100.7", "port": 2222, "user": "ops",
                                 "privateKeys": ["file:///C:/keys/id_ed25519"], "forwardedPorts": []},
                     "group": "g1"},
                    {"type": "local", "name": "shell"}
                ],
                "groups": [{"id": "g1", "name": "生产"}],
                "note": "第一行\n\n第三行",
                "empty": null
            })
        );
    }
}
