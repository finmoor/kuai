//! Codex 把命令包在 shell 里交来：Windows 上是 `"…\pwsh.exe" -Command "…"`，Linux 上是 `bash -lc '…'`，
//! 外层按 POSIX 规则拼（反斜杠成双）；PowerShell 里的读文件、列目录、搜索它也不归类。
//! 这里剥掉外壳；PowerShell 里单条的读取、列出、搜索归类。

use fr_core::agent::ToolClass;

/// 读取、列出、搜索。
#[derive(Debug, PartialEq, Eq)]
pub struct Quiet {
    pub class: ToolClass,
    pub target: String,
    pub detail: String,
}

/// 剥掉外壳的命令；认不出外壳就原样。
pub fn shown(raw: &str) -> String {
    unwrap(raw)
        .map(|(_, inner)| inner)
        .unwrap_or_else(|| raw.to_string())
}

/// PowerShell 里单条的读取、列出、搜索；后面可以接 `Select-Object -First 50` 这类截取。
pub fn classify(raw: &str) -> Option<Quiet> {
    let (Shell::Pwsh, inner) = unwrap(raw)? else {
        return None;
    };
    let segments = pwsh_segments(&inner)?;
    let (first, rest) = segments.split_first()?;
    if !rest.iter().all(|segment| is_trim(segment)) {
        return None;
    }
    let (verb, args) = first.split_first()?;
    match verb.to_ascii_lowercase().as_str() {
        "get-content" | "gc" | "cat" | "type" => read(args),
        "get-childitem" | "gci" | "ls" | "dir" => list(args),
        "select-string" | "sls" => select_string(args),
        "rg" | "rg.exe" => rg(args),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shell {
    Pwsh,
    Posix,
    Cmd,
}

/// `程序 选项… -Command 命令` 这类：(哪种 shell, 里面的命令)。
fn unwrap(raw: &str) -> Option<(Shell, String)> {
    let words = posix_words(raw.trim())?;
    let (program, rest) = words.split_first()?;
    let name = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase();
    let (shell, inner) = match name.strip_suffix(".exe").unwrap_or(&name) {
        "pwsh" | "powershell" => {
            let at = rest.iter().position(|word| {
                let flag = word.trim_start_matches(['-', '/']).to_ascii_lowercase();
                word.len() > flag.len() && (flag == "c" || flag == "command")
            })?;
            (Shell::Pwsh, rest[at + 1..].join(" "))
        }
        "bash" | "sh" | "zsh" | "dash" | "ksh" => {
            // 前面都是选项，带 c 的那个后面一个词是命令
            let at = rest.iter().position(|word| {
                !word.starts_with('-') || (!word.starts_with("--") && word.contains('c'))
            })?;
            if !rest[at].starts_with('-') {
                return None;
            }
            (Shell::Posix, rest.get(at + 1)?.clone())
        }
        "cmd" => {
            let at = rest.iter().position(|word| {
                !word.starts_with('/')
                    || word.eq_ignore_ascii_case("/c")
                    || word.eq_ignore_ascii_case("/k")
            })?;
            if !rest[at].starts_with('/') {
                return None;
            }
            (Shell::Cmd, rest[at + 1..].join(" "))
        }
        _ => return None,
    };
    let inner = inner.trim();
    (!inner.is_empty() && inner != "-").then(|| (shell, inner.to_string()))
}

/// POSIX 的拆词：单引号里原样；双引号里 `\` 只转义 `$`、`` ` ``、`"`、`\`；引号外 `\` 转义下一个字。
/// 引号不配对是 None。
fn posix_words(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            '\'' => {
                started = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        ch => word.push(ch),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            ch @ ('$' | '`' | '"' | '\\') => word.push(ch),
                            '\n' => {}
                            ch => {
                                word.push('\\');
                                word.push(ch);
                            }
                        },
                        ch => word.push(ch),
                    }
                }
            }
            '\\' => {
                started = true;
                match chars.next() {
                    Some('\n') => {}
                    Some(ch) => word.push(ch),
                    None => word.push('\\'),
                }
            }
            ch => {
                started = true;
                word.push(ch);
            }
        }
    }
    if started {
        words.push(word);
    }
    Some(words)
}

/// PowerShell 一行按 `|` 分段、每段拆词：单引号里原样（`''` 是一个 `'`），双引号里 `""` 是一个 `"`。
/// 有多条语句、重定向、变量、子表达式、数组、转义就不拆（None）。
fn pwsh_segments(text: &str) -> Option<Vec<Vec<String>>> {
    let mut segments = vec![Vec::new()];
    let mut word = String::new();
    let mut started = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' | '\r' | ';' | '&' | '>' | '<' | '(' | ')' | '{' | '}' | '$' | '@' | ',' | '`'
            | '#' => return None,
            ' ' | '\t' | '|' => {
                if started {
                    segments.last_mut()?.push(std::mem::take(&mut word));
                    started = false;
                }
                if c == '|' {
                    segments.push(Vec::new());
                }
            }
            '\'' => {
                started = true;
                loop {
                    match chars.next()? {
                        '\'' if chars.peek() == Some(&'\'') => {
                            chars.next();
                            word.push('\'');
                        }
                        '\'' => break,
                        ch => word.push(ch),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next()? {
                        '"' if chars.peek() == Some(&'"') => {
                            chars.next();
                            word.push('"');
                        }
                        '"' => break,
                        '$' | '`' => return None,
                        ch => word.push(ch),
                    }
                }
            }
            ch => {
                started = true;
                word.push(ch);
            }
        }
    }
    if started {
        segments.last_mut()?.push(word);
    }
    segments
        .iter()
        .all(|segment| !segment.is_empty())
        .then_some(segments)
}

/// 只截取输出的：`Select-Object -First 50` 这类。
fn is_trim(words: &[String]) -> bool {
    let Some((verb, args)) = words.split_first() else {
        return false;
    };
    if !matches!(
        verb.to_ascii_lowercase().as_str(),
        "select-object" | "select"
    ) {
        return false;
    }
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let known = matches!(
            arg.to_ascii_lowercase().as_str(),
            "-first" | "-last" | "-skip" | "-skiplast"
        );
        let count = args
            .next()
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if !known || !count {
            return false;
        }
    }
    true
}

/// 具名参数（小写、不带 `-`）和值。
type Named<'a> = Vec<(String, &'a str)>;

/// PowerShell 命令的参数：(具名的, 位置的)。`values` 带值、`switches` 不带值，都是小写、不带 `-`；
/// 别的参数认不出就 None。`-Name:值` 也认。
fn cmdlet_args<'a>(
    args: &'a [String],
    values: &[&str],
    switches: &[&str],
) -> Option<(Named<'a>, Vec<&'a str>)> {
    let mut named = Vec::new();
    let mut positional = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(param) = arg.strip_prefix('-').filter(|param| {
            param
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
        }) else {
            positional.push(arg.as_str());
            continue;
        };
        let (name, attached) = match param.split_once(':') {
            Some((name, value)) => (name.to_ascii_lowercase(), Some(value)),
            None => (param.to_ascii_lowercase(), None),
        };
        if values.contains(&name.as_str()) {
            let value = match attached {
                Some(value) => value,
                None => args.next()?.as_str(),
            };
            named.push((name, value));
        } else if !switches.contains(&name.as_str()) {
            return None;
        }
    }
    Some((named, positional))
}

fn is_path(name: &str) -> bool {
    matches!(name, "path" | "literalpath" | "lp" | "pspath")
}

fn values_of<'a>(named: &Named<'a>, pick: fn(&str) -> bool) -> Vec<&'a str> {
    named
        .iter()
        .filter(|(name, _)| pick(name))
        .map(|(_, value)| *value)
        .collect()
}

fn read(args: &[String]) -> Option<Quiet> {
    let (named, positional) = cmdlet_args(
        args,
        &[
            "path",
            "literalpath",
            "lp",
            "pspath",
            "encoding",
            "totalcount",
            "head",
            "first",
            "tail",
            "last",
            "readcount",
            "delimiter",
            "stream",
        ],
        &["raw", "force", "wait", "asbytestream"],
    )?;
    let mut paths = values_of(&named, is_path);
    paths.extend(positional);
    let (target, rest) = paths.split_first()?;
    Some(Quiet {
        class: ToolClass::Read,
        target: target.to_string(),
        detail: rest.join(", "),
    })
}

fn list(args: &[String]) -> Option<Quiet> {
    let (named, positional) = cmdlet_args(
        args,
        &[
            "path",
            "literalpath",
            "lp",
            "pspath",
            "filter",
            "include",
            "exclude",
            "depth",
            "attributes",
        ],
        &[
            "recurse",
            "force",
            "name",
            "file",
            "directory",
            "hidden",
            "readonly",
            "system",
            "followsymlink",
        ],
    )?;
    let mut paths = values_of(&named, is_path);
    let mut positional = positional.into_iter();
    // 第一个位置参数是路径，第二个是 -Filter
    if paths.is_empty() {
        paths.extend(positional.next());
    }
    let mut filters = values_of(&named, |name| matches!(name, "filter" | "include"));
    filters.extend(positional);
    Some(Quiet {
        class: ToolClass::List,
        target: paths.join(", "),
        detail: filters.join(", "),
    })
}

fn select_string(args: &[String]) -> Option<Quiet> {
    let (named, positional) = cmdlet_args(
        args,
        &[
            "pattern",
            "path",
            "literalpath",
            "lp",
            "pspath",
            "encoding",
            "context",
            "include",
            "exclude",
            "culture",
        ],
        &[
            "simplematch",
            "casesensitive",
            "list",
            "quiet",
            "notmatch",
            "allmatches",
            "raw",
            "noemphasis",
        ],
    )?;
    let mut positional = positional.into_iter();
    let mut patterns = values_of(&named, |name| name == "pattern");
    if patterns.is_empty() {
        patterns.extend(positional.next());
    }
    if patterns.is_empty() {
        return None;
    }
    let mut paths = values_of(&named, is_path);
    paths.extend(positional);
    Some(Quiet {
        class: ToolClass::Search,
        target: patterns.join(" | "),
        detail: paths.join(", "),
    })
}

/// ripgrep：`--files` 是列出，别的是搜索。
fn rg(args: &[String]) -> Option<Quiet> {
    /// 带值的短选项
    const SHORT: &str = "efgtTmABCjMEdr";
    /// 带值的长选项
    const LONG: &[&str] = &[
        "regexp",
        "file",
        "glob",
        "iglob",
        "type",
        "type-not",
        "max-count",
        "after-context",
        "before-context",
        "context",
        "threads",
        "max-columns",
        "encoding",
        "replace",
        "max-depth",
        "max-filesize",
        "sort",
        "sortr",
        "color",
        "colors",
        "path-separator",
        "type-add",
        "pre",
        "pre-glob",
        "context-separator",
        "engine",
        "ignore-file",
    ];
    let mut patterns = Vec::new();
    let mut globs = Vec::new();
    let mut positional = Vec::new();
    let mut files = false;
    let mut ended = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if ended || arg == "-" || !arg.starts_with('-') {
            positional.push(arg.as_str());
            continue;
        }
        if arg == "--" {
            ended = true;
            continue;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (name, attached) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            if name == "files" {
                files = true;
            } else if LONG.contains(&name) {
                let value = match attached {
                    Some(value) => value,
                    None => args.next()?.as_str(),
                };
                match name {
                    "regexp" => patterns.push(value),
                    "glob" | "iglob" => globs.push(value),
                    _ => {}
                }
            }
            continue;
        }
        // 短选项连写：带值的那个字后面就是值，没有就取下一个词
        let flags = &arg[1..];
        if let Some((at, flag)) = flags.char_indices().find(|(_, c)| SHORT.contains(*c)) {
            let rest = &flags[at + flag.len_utf8()..];
            let value = match rest.is_empty() {
                true => args.next()?.as_str(),
                false => rest,
            };
            match flag {
                'e' => patterns.push(value),
                'g' => globs.push(value),
                _ => {}
            }
        }
    }
    if files {
        return Some(Quiet {
            class: ToolClass::List,
            target: positional.join(", "),
            detail: globs.join(", "),
        });
    }
    if patterns.is_empty() {
        if positional.is_empty() {
            return None;
        }
        patterns.push(positional.remove(0));
    }
    Some(Quiet {
        class: ToolClass::Search,
        target: patterns.join(" | "),
        detail: positional.join(", "),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Codex 在 Windows 上交来的样子
    fn pwsh(quoted: &str) -> String {
        format!(r#""C:\\Program Files\\PowerShell\\7\\pwsh.exe" -Command {quoted}"#)
    }

    fn quiet(class: ToolClass, target: &str, detail: &str) -> Option<Quiet> {
        Some(Quiet {
            class,
            target: target.into(),
            detail: detail.into(),
        })
    }

    #[test]
    fn 剥外壳() {
        assert_eq!(
            shown(&pwsh(
                r#""Get-Content -Raw -Encoding UTF8 -LiteralPath 'src/greet.py'""#
            )),
            "Get-Content -Raw -Encoding UTF8 -LiteralPath 'src/greet.py'"
        );
        assert_eq!(
            shown(&pwsh("'git rev-parse --show-toplevel'")),
            "git rev-parse --show-toplevel"
        );
        assert_eq!(
            shown(&pwsh(r#""rg --files -g '"'!.git'"'""#)),
            "rg --files -g '!.git'"
        );
        assert_eq!(
            shown(r#"powershell.exe -NoProfile -Command Get-ChildItem src"#),
            "Get-ChildItem src"
        );
        assert_eq!(shown("/bin/bash -lc 'make test'"), "make test");
        assert_eq!(shown(r#"bash -c "echo \"a\\b\" \x""#), r#"echo "a\b" \x"#);
        assert_eq!(shown(r#"cmd.exe /d /c "dir /b""#), "dir /b");
        // 不是外壳、引号不配对、命令从标准输入读：原样
        for raw in [
            "git status",
            r#"pwsh -Command "Get-Content a"#,
            "pwsh -Command -",
            "bash script.sh",
        ] {
            assert_eq!(shown(raw), raw);
        }
    }

    #[test]
    fn 归类() {
        assert_eq!(
            classify(&pwsh(
                r#""Get-Content -Raw -Encoding UTF8 -LiteralPath 'src/greet.py'""#
            )),
            quiet(ToolClass::Read, "src/greet.py", "")
        );
        assert_eq!(
            classify(&pwsh(
                r#""Get-Content -LiteralPath:'C:\\w\\it''s.md' | Select-Object -Skip 10 -First 80""#
            )),
            quiet(ToolClass::Read, r"C:\w\it's.md", "")
        );
        assert_eq!(
            classify(&pwsh(
                r#""rg --files --hidden --max-depth 2 -g AGENTS.md -g '"'!.git'"'""#
            )),
            quiet(ToolClass::List, "", "AGENTS.md, !.git")
        );
        assert_eq!(
            classify(&pwsh("'Get-ChildItem -Force src *.py'")),
            quiet(ToolClass::List, "src", "*.py")
        );
        assert_eq!(
            classify(&pwsh(r#""rg -n --glob '*.rs' -C2 'fn main' crates""#)),
            quiet(ToolClass::Search, "fn main", "crates")
        );
        assert_eq!(
            classify(&pwsh(r#""rg -ie todo -- -x""#)),
            quiet(ToolClass::Search, "todo", "-x")
        );
        assert_eq!(
            classify(&pwsh("'Select-String -Path src/*.py -Pattern greet'")),
            quiet(ToolClass::Search, "greet", "src/*.py")
        );
        // 不归类：别的命令、多条、变量、重定向、认不出的参数、接着处理输出
        for quoted in [
            "'git status'",
            "'Get-Content a; Get-Content b'",
            r"'Get-Content $env:TEMP\x'",
            "'Get-Content a > b'",
            "'Get-Content -Bogus a'",
            "'Get-Content a | Set-Content b'",
            "'Get-Content a | Select-Object -First x'",
            "'Get-Content'",
        ] {
            assert_eq!(classify(&pwsh(quoted)), None, "{quoted}");
        }
        // 只认 PowerShell 的
        assert_eq!(classify("bash -lc 'cat a.md'"), None);
        assert_eq!(classify("cat a.md"), None);
    }
}
