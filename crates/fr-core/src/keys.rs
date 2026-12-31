//! 按键变成发给终端里程序的字节（xterm 的那一套转义序列）。桌面端的按键、`term.keys` 的键名、
//! `term.send` 的粘贴都走这里。

use anyhow::{Result, bail};

use crate::program::Program;
use crate::tf;

/// 一次按键。`key` 是小写的键名（`enter`、`up`、`f5`），字母、符号键是那个字本身。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Press {
    pub key: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// 按着 Alt 时实际打出来的字（上档的符号）；不知道为空
    pub typed: Option<String>,
}

/// 「不是直接打字」的键要发的字节：回车、方向键、功能键、Ctrl 和 Alt 的组合。`None` 表示普通打字
/// （桌面端由系统当文字送进来）。`app_cursor`：程序把方向键切到了「应用模式」（vim、less 会切）。
pub fn encode(press: &Press, app_cursor: bool) -> Option<Vec<u8>> {
    let (ctrl, alt, shift) = (press.ctrl, press.alt, press.shift);
    // xterm 的修饰键编号：1 加上 Shift 1、Alt 2、Ctrl 4
    let code = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;
    let plain = code == 1;
    let text = |s: &str| Some(s.as_bytes().to_vec());
    // 前面带 ESC 就是 Alt
    let with_alt = |mut bytes: Vec<u8>| {
        if alt {
            bytes.insert(0, 0x1b);
        }
        Some(bytes)
    };

    let key = press.key.as_str();
    match key {
        // Shift+回车、Alt+回车发 ESC 加回车：写提示词的程序（Claude Code 等）拿它当「换行不提交」
        "enter" if shift || alt => text("\x1b\r"),
        "enter" => text("\r"),
        "tab" if shift => text("\x1b[Z"),
        "tab" => with_alt(vec![b'\t']),
        "escape" => with_alt(vec![0x1b]),
        "backspace" if ctrl => with_alt(vec![0x08]),
        "backspace" => with_alt(vec![0x7f]),
        "space" if ctrl => with_alt(vec![0]),
        "space" if alt => text("\x1b "),
        "up" | "down" | "right" | "left" | "home" | "end" => {
            let letter = match key {
                "up" => 'A',
                "down" => 'B',
                "right" => 'C',
                "left" => 'D',
                "home" => 'H',
                _ => 'F',
            };
            if !plain {
                Some(format!("\x1b[1;{code}{letter}").into_bytes())
            } else if app_cursor {
                Some(format!("\x1bO{letter}").into_bytes())
            } else {
                Some(format!("\x1b[{letter}").into_bytes())
            }
        }
        "insert" | "delete" | "pageup" | "pagedown" => {
            let number = match key {
                "insert" => 2,
                "delete" => 3,
                "pageup" => 5,
                _ => 6,
            };
            tilde(number, code)
        }
        "f1" | "f2" | "f3" | "f4" => {
            let letter = (b'P' + key.as_bytes()[1] - b'1') as char;
            if plain {
                Some(format!("\x1bO{letter}").into_bytes())
            } else {
                Some(format!("\x1b[1;{code}{letter}").into_bytes())
            }
        }
        "f5" => tilde(15, code),
        "f6" => tilde(17, code),
        "f7" => tilde(18, code),
        "f8" => tilde(19, code),
        "f9" => tilde(20, code),
        "f10" => tilde(21, code),
        "f11" => tilde(23, code),
        "f12" => tilde(24, code),
        _ => {
            let mut chars = key.chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else {
                return None;
            };
            if ctrl {
                // Ctrl+字母是 1 到 26 号控制字符，另外几个符号各有对应
                let byte = match ch.to_ascii_lowercase() {
                    c @ 'a'..='z' => c as u8 - b'a' + 1,
                    '@' | '2' => 0,
                    '[' | '3' => 0x1b,
                    '\\' | '4' => 0x1c,
                    ']' | '5' => 0x1d,
                    '^' | '6' => 0x1e,
                    '_' | '/' | '-' | '7' => 0x1f,
                    '8' | '?' => 0x7f,
                    _ => return None,
                };
                with_alt(vec![byte])
            } else if alt {
                // Alt+字：ESC 加上这个字（按了 Shift 就是大写或上档的符号）
                let typed = press.typed.clone().unwrap_or_else(|| match shift {
                    true => ch.to_uppercase().to_string(),
                    false => ch.to_string(),
                });
                Some(format!("\x1b{typed}").into_bytes())
            } else {
                None
            }
        }
    }
}

/// `ESC [ 数字 ~` 这一类键（Insert、Delete、翻页、F5 以后的功能键）。
fn tilde(number: u8, code: u8) -> Option<Vec<u8>> {
    Some(if code == 1 {
        format!("\x1b[{number}~").into_bytes()
    } else {
        format!("\x1b[{number};{code}~").into_bytes()
    })
}

/// 键名解析成按键：`Enter`、`Esc`、`Ctrl+C`、`Shift+Tab`、`Alt+Enter`、`F5`、`PageUp`、`a`。不分
/// 大小写（单个字照原样），修饰键用 `+` 连在前面。
pub fn parse(name: &str) -> Result<Press> {
    let unknown = || anyhow::anyhow!(tf!("未知按键：{name}", name = name));
    // 最后一段是键本身，`+` 自己也能当键（`+`、`Shift++`）
    let (mods, key) = match name.strip_suffix("++") {
        _ if name == "+" => ("", "+"),
        Some(mods) => (mods, "+"),
        None => name.rsplit_once('+').unwrap_or(("", name)),
    };
    if key.is_empty() {
        bail!(unknown());
    }
    let mut press = Press::default();
    for part in mods.split('+').filter(|_| !mods.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => press.ctrl = true,
            "alt" | "meta" => press.alt = true,
            "shift" => press.shift = true,
            _ => bail!(unknown()),
        }
    }
    let lower = key.to_ascii_lowercase();
    press.key = match lower.as_str() {
        "enter" | "return" => "enter".into(),
        "esc" | "escape" => "escape".into(),
        "tab" | "backspace" | "space" | "up" | "down" | "left" | "right" | "home" | "end" => lower,
        "insert" | "ins" => "insert".into(),
        "delete" | "del" => "delete".into(),
        "pageup" | "pgup" => "pageup".into(),
        "pagedown" | "pgdn" => "pagedown".into(),
        f if f.len() > 1
            && f.starts_with('f')
            && f[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) =>
        {
            lower
        }
        _ if key.chars().count() == 1 => key.to_string(),
        _ => bail!(unknown()),
    };
    Ok(press)
}

/// 照键名要发的字节（`term.keys`）：普通的字发它本身（按着 Shift 是大写）。终端里表示不了的组合
/// （`Ctrl+.`）报错。
pub fn bytes(name: &str, app_cursor: bool) -> Result<Vec<u8>> {
    let press = parse(name)?;
    if let Some(bytes) = encode(&press, app_cursor) {
        return Ok(bytes);
    }
    if press.ctrl || press.alt {
        bail!(tf!("终端无法发送此组合键：{name}", name = name));
    }
    let text = match press.key.as_str() {
        "space" => " ".to_string(),
        key if press.shift => key.to_uppercase(),
        key => key.to_string(),
    };
    Ok(text.into_bytes())
}

/// 按下 `name` 时终端报上来的几种写法：[`bytes`] 的，和程序让终端换了报法以后的（kitty 键盘协议、
/// xterm 的 modifyOtherKeys）。
pub fn reports(name: &str) -> Result<Vec<Vec<u8>>> {
    let mut all = vec![bytes(name, false)?];
    let press = parse(name)?;
    let mut key = press.key.chars();
    if (press.ctrl || press.alt)
        && let (Some(key), None) = (key.next(), key.next())
    {
        let held = 1 + u8::from(press.shift) + 2 * u8::from(press.alt) + 4 * u8::from(press.ctrl);
        let code = u32::from(key.to_ascii_lowercase());
        all.push(format!("\x1b[{code};{held}u").into_bytes());
        all.push(format!("\x1b[27;{held};{code}~").into_bytes());
    }
    Ok(all)
}

/// 滚一格滚轮报给要了鼠标的程序的字节（见 [`mouse_report`]）：上 64、下 65。
pub fn wheel_report(
    up: bool,
    col: usize,
    row: usize,
    extra: u8,
    sgr: bool,
    utf8: bool,
) -> Option<Vec<u8>> {
    mouse_report(if up { 64 } else { 65 } + extra, false, col, row, sgr, utf8)
}

/// 鼠标的一下报给要了鼠标的程序的字节（xterm 的写法）。`button`：左 0、中 1、右 2、滚轮 64/65，
/// 加上修饰键（Shift 4、Alt 8、Ctrl 16），挪动再加 32（没按键挪动是 35）；`release` 是松开。
/// `col`、`row` 从 0 起。程序开了 SGR（`sgr`）就用它（松开用小写 m，按键号不变），开了 UTF-8 坐标
/// （`utf8`）次之，都没开是最早的写法（松开不分哪个键，按键号是 3）；后两种表示不了的坐标（最早的
/// 写法超过 223）不报。
pub fn mouse_report(
    button: u8,
    release: bool,
    col: usize,
    row: usize,
    sgr: bool,
    utf8: bool,
) -> Option<Vec<u8>> {
    if sgr {
        let end = if release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{button};{};{}{end}", col + 1, row + 1).into_bytes());
    }
    let button = if release { button & !0b11 | 3 } else { button };
    let mut out = b"\x1b[M".to_vec();
    out.push(32 + button);
    for value in [col + 1, row + 1] {
        let code = u32::try_from(32 + value).ok()?;
        match utf8 {
            true if code <= 0x7ff => {
                let mut buf = [0; 4];
                out.extend_from_slice(char::from_u32(code)?.encode_utf8(&mut buf).as_bytes());
            }
            false if code <= 0xff => out.push(code as u8),
            _ => return None,
        }
    }
    Some(out)
}

/// 「括号粘贴」的标记：开头、结尾。
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// 粘贴进去的文字：程序开了「括号粘贴」就包上标记（它知道这是粘贴的，不会一行行当命令执行）。换行都写成
/// 回车，和别的终端一样：写成换行符的，Windows 上照按键读的程序收到的是 Ctrl+回车。文字里的 ESC 去掉，
/// 免得粘贴的内容冒充按键。
pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace('\x1b', "");
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    match bracketed {
        true => format!("\x1b[200~{text}\x1b[201~").into_bytes(),
        false => text.into_bytes(),
    }
}

/// 交给 AI 程序、马上要按回车的 `text`，两头该补的补一个空格，各家发的时候都会去掉：
///
/// - 末尾是补全的记号（`@文件`、`$技能`）或反斜杠的。不补的，补全的菜单开着，回车是选中那一项（Codex、OpenCode、
///   CodeBuddy）；反斜杠加回车是换行（Claude Code、pi）。
/// - 开头是 `?`、程序一个键一个键读字的（`by_key`，见 [`crate::program::Term::newline`]）：空的输入框里按 `?` 是看
///   快捷键，这个字就没了。
pub fn guarded(text: &str, by_key: bool) -> std::borrow::Cow<'_, str> {
    let last = (text.rsplit(char::is_whitespace).next()).unwrap_or_default();
    let after = last.contains(['@', '$']) || last.ends_with('\\');
    let space = |need: bool| if need { " " } else { "" };
    match (by_key && text.starts_with('?'), after) {
        (false, false) => text.into(),
        (before, after) => format!("{}{text}{}", space(before), space(after)).into(),
    }
}

/// 说给 `program` 的 `text`：开头是 `!` 的前面垫一个字（[`crate::program::Term::veil`]）。好几家（Claude Code、
/// Codex、pi）的输入框把 `!` 开头的当命令，不问就在 shell 里运行，权限模式管不着；对话里写的、任务的首条消息是说给
/// AI 的，`!123` 也常是合并请求。人在终端里自己敲的不经过这里。
pub fn said(text: &str, program: Program) -> std::borrow::Cow<'_, str> {
    match text.trim_start().starts_with('!') {
        true => format!("{}{text}", program.spec().term.veil).into(),
        false => text.into(),
    }
}

/// 是 `/命令` 开头的；`/home/a.txt` 这样的路径不是。
pub fn is_command(text: &str) -> bool {
    let first = text.split_whitespace().next().unwrap_or_default();
    (first.strip_prefix('/')).is_some_and(|name| !name.is_empty() && !name.contains(['/', '.']))
}

/// 去掉 [`said`] 垫的那个字，照原来写的显示。
pub fn unsaid(text: &str) -> &str {
    (text.strip_prefix(['\u{200b}', ' ']))
        .filter(|rest| rest.trim_start().starts_with('!'))
        .unwrap_or(text)
}

/// `bytes` 分成几段，依次是：粘贴的（两头的标记去掉，写着真）、别的。没有结尾标记的，后面都是粘贴的。
pub fn pastes(bytes: &[u8]) -> Vec<(bool, &[u8])> {
    let find = |text: &[u8], mark: &[u8]| text.windows(mark.len()).position(|at| at == mark);
    let (mut all, mut rest) = (Vec::new(), bytes);
    while !rest.is_empty() {
        let start = find(rest, PASTE_START).unwrap_or(rest.len());
        if start > 0 {
            all.push((false, &rest[..start]));
        }
        let Some(inner) = rest.get(start + PASTE_START.len()..) else {
            break;
        };
        let end = find(inner, PASTE_END);
        all.push((true, &inner[..end.unwrap_or(inner.len())]));
        rest = end.map_or(&[], |end| &inner[end + PASTE_END.len()..]);
    }
    all
}

/// 里面有没有按下回车：粘贴的文字里的换行、Alt+回车不算。
pub fn enters(bytes: &[u8]) -> bool {
    let enter = |text: &[u8]| {
        (text.iter().enumerate())
            .any(|(at, byte)| *byte == b'\r' && (at == 0 || text[at - 1] != 0x1b))
    };
    (pastes(bytes).into_iter()).any(|(pasted, text)| !pasted && enter(text))
}

/// 里面有没有按下 Ctrl+C（两种写法都算）：粘贴的不算。
pub fn breaks(bytes: &[u8]) -> bool {
    let kitty: &[u8] = b"\x1b[99;5u";
    let broke =
        |text: &[u8]| text.contains(&3) || text.windows(kitty.len()).any(|part| part == kitty);
    (pastes(bytes).into_iter()).any(|(pasted, text)| !pasted && broke(text))
}

/// 粘贴的文字里有没有换行。
pub fn pastes_lines(bytes: &[u8]) -> bool {
    let line = |text: &[u8]| text.iter().any(|byte| matches!(byte, b'\r' | b'\n'));
    (pastes(bytes).into_iter()).any(|(pasted, text)| pasted && line(text))
}

/// 粘贴的文字改成一行行敲进去：去掉标记，换行换成 `newline` 这个键的字节。给收不到标记的程序，见
/// [`crate::program::Term::newline`]。
pub fn type_pastes(bytes: &[u8], newline: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for (pasted, text) in pastes(bytes) {
        if !pasted {
            out.extend_from_slice(text);
            continue;
        }
        let mut rest = text;
        while let Some(at) = rest.iter().position(|byte| matches!(byte, b'\r' | b'\n')) {
            out.extend_from_slice(&rest[..at]);
            out.extend_from_slice(newline);
            let two = rest[at..].starts_with(b"\r\n");
            rest = &rest[at + 1 + usize::from(two)..];
        }
        out.extend_from_slice(rest);
    }
    out
}

/// 替用户插进输入框的字：去掉控制字符和末尾的换行。没开「括号粘贴」的，中间的换行、制表符会被当成按键，
/// 换成空格。
pub fn insertable(text: &str, bracketed: bool) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    (text.trim_end_matches('\n').chars())
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .map(|c| match c {
            '\n' | '\t' if !bracketed => ' ',
            c => c,
        })
        .collect()
}

/// 把几个文件路径变成写给程序的字节：每个路径是一次粘贴（程序开了「括号粘贴」就包上标记），
/// 后面跟一个空格。Claude Code、Codex 这类程序按「一次粘贴是不是一个图片路径」来认图片。
/// `windows`：路径是 Windows 上的（引号的加法不一样）。电脑、手机往终端里发文件都走这里。
pub fn paste_paths(paths: &[String], bracketed: bool, windows: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    for path in paths {
        bytes.extend(paste(&quote_path(path, windows), bracketed));
        bytes.push(b' ');
    }
    bytes
}

/// 路径里有空格、引号这些就加引号，没有就原样。
pub fn quote_path(path: &str, windows: bool) -> String {
    if windows {
        // PowerShell（和 Git Bash）的双引号里 `$(…)`、`$变量`、反引号会被展开执行：带这两个字符的
        // 用单引号，里面的单引号写两遍，原样不展开
        if path.contains(['$', '`']) {
            return format!("'{}'", path.replace('\'', "''"));
        }
        // 别的和 Windows 终端拖文件进去一样：有空格（或者 shell 里有特殊意思的字符）才加双引号
        let special = |c: char| c.is_whitespace() || "&()^;'`$,{}[]".contains(c);
        return match path.contains(special) {
            true => format!("\"{path}\""),
            false => path.to_string(),
        };
    }
    crate::git::sh_quote(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 每个路径是一次粘贴_后面跟空格() {
        let paths = [
            "/root/.kuai/drop/a.png".to_string(),
            "/tmp/b c.txt".to_string(),
        ];
        assert_eq!(
            paste_paths(&paths, true, false),
            b"\x1b[200~/root/.kuai/drop/a.png\x1b[201~ \x1b[200~'/tmp/b c.txt'\x1b[201~ "
        );
        assert_eq!(
            paste_paths(&paths, false, false),
            b"/root/.kuai/drop/a.png '/tmp/b c.txt' "
        );
        assert!(paste_paths(&[], true, false).is_empty());
    }

    #[test]
    fn 终端换了报法的键也认得出() {
        let of = |name: &str| reports(name).unwrap();
        let plain: [&[u8]; 3] = [b"\x1d", b"\x1b[93;5u", b"\x1b[27;5;93~"];
        assert_eq!(of("Ctrl+]"), plain);
        assert_eq!(of("Alt+q")[1], b"\x1b[113;3u");
        // 功能键只有一种写法
        assert_eq!(of("F12"), [b"\x1b[24~"]);
    }

    #[test]
    fn 插进输入框的_不会替用户按键() {
        let text = "看\x1b[31m 这个\r\n\t第二行\x03 \n\r\n";
        assert_eq!(insertable(text, true), "看[31m 这个\n\t第二行 ");
        assert_eq!(insertable(text, false), "看[31m 这个  第二行 ");
        assert_eq!(insertable("\n", true), "");
    }

    #[test]
    fn 路径里有空格和引号才加引号() {
        // 服务器上（POSIX shell）
        assert_eq!(
            quote_path("/root/.kuai/drop/截图-2.png", false),
            "/root/.kuai/drop/截图-2.png"
        );
        assert_eq!(
            quote_path("/a/it's here.png", false),
            r"'/a/it'\''s here.png'"
        );
        assert_eq!(quote_path("/a/$(x).png", false), "'/a/$(x).png'");
        // Windows 上
        assert_eq!(quote_path(r"C:\Users\me\a.png", true), r"C:\Users\me\a.png");
        assert_eq!(
            quote_path(r"C:\Users\me\图 1.png", true),
            "\"C:\\Users\\me\\图 1.png\""
        );
        assert_eq!(quote_path(r"D:\a&b\c.txt", true), "\"D:\\a&b\\c.txt\"");
        // PowerShell 的双引号里会展开的：用单引号，单引号写两遍
        assert_eq!(quote_path(r"D:\a$(calc).txt", true), r"'D:\a$(calc).txt'");
        assert_eq!(quote_path(r"D:\it's `x`.txt", true), r"'D:\it''s `x`.txt'");
    }

    fn sent(name: &str) -> String {
        String::from_utf8(bytes(name, false).unwrap()).unwrap()
    }

    #[test]
    fn 键名() {
        assert_eq!(sent("Enter"), "\r");
        assert_eq!(sent("Esc"), "\x1b");
        assert_eq!(sent("Ctrl+C"), "\x03");
        assert_eq!(sent("ctrl+alt+c"), "\x1b\x03");
        assert_eq!(sent("Shift+Tab"), "\x1b[Z");
        assert_eq!(sent("Alt+Enter"), "\x1b\r");
        assert_eq!(sent("PageDown"), "\x1b[6~");
        assert_eq!(sent("F5"), "\x1b[15~");
        assert_eq!(sent("Ctrl+Up"), "\x1b[1;5A");
        assert_eq!(
            String::from_utf8(bytes("Up", true).unwrap()).unwrap(),
            "\x1bOA"
        );
        // 普通的字：本身，Shift 是大写；+ 自己也是键
        assert_eq!(sent("a"), "a");
        assert_eq!(sent("Shift+a"), "A");
        assert_eq!(sent("Space"), " ");
        assert_eq!(sent("+"), "+");
        assert_eq!(sent("Shift++"), "+");
        for bad in ["", "Ctrl+", "Hyper+a", "F13", "abc", "Ctrl+Foo"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        // 终端里表示不了的组合
        assert!(bytes("Ctrl+.", false).is_err());
    }

    #[test]
    fn 粘贴() {
        assert_eq!(paste("a\r\nb\nc", false), b"a\rb\rc");
        assert_eq!(paste("a\r\nb\nc", true), b"\x1b[200~a\rb\rc\x1b[201~");
        // 里面的 ESC 去掉，冒充不了「粘贴结束」
        assert_eq!(paste("x\x1b[201~y", true), b"\x1b[200~x[201~y\x1b[201~");
    }

    #[test]
    fn 末尾是补全的记号_反斜杠的_开头是问号的补空格() {
        for text in [
            "看 @a.txt",
            "@a",
            "用 $skill",
            "第一行\n看@src/a.rs",
            r"C:\tmp\",
            "a@b.c",
        ] {
            assert_eq!(guarded(text, false), format!("{text} "));
        }
        for text in [
            "",
            "一句话",
            "看 @a.txt 这个",
            "看 @a.txt ",
            "/compact",
            "#12",
            "$5 块\n好",
            "？中文的问号",
        ] {
            assert_eq!(guarded(text, false), text);
            assert_eq!(guarded(text, true), text);
        }
        assert_eq!(guarded("?为什么", false), "?为什么");
        assert_eq!(guarded("?为什么", true), " ?为什么");
        assert_eq!(guarded("?看 @a.txt", true), " ?看 @a.txt ");
        // 感叹号开头的不能当命令运行：垫一个去掉空白也还在的字；Claude Code 垫空格
        for program in [Program::CLAUDE, Program::CODEX, Program::AGY] {
            for text in ["!ls", " !123 看看", "!\n第二行"] {
                let sent = said(text, program);
                assert!(!sent.starts_with('!'), "{sent:?}");
                assert_eq!(sent.trim().starts_with('!'), program == Program::CLAUDE);
                assert_eq!(unsaid(&sent), text);
            }
            for text in ["看 !123", "", "\u{200b}别的", " 空格开头"] {
                assert_eq!((said(text, program).as_ref(), unsaid(text)), (text, text));
            }
        }
        for text in ["/clear", " /plugin:some 别的", "/清空\n第二行"] {
            assert!(is_command(text), "{text}");
        }
        for text in ["/home/a.txt 看看", "/a.txt", "/ 开头", "说 /clear", ""] {
            assert!(!is_command(text), "{text}");
        }
    }

    #[test]
    fn 粘贴的换行不算按回车() {
        assert!(enters(b"\r") && enters(b"ls\r"));
        assert!(!enters(b"") && !enters(b"ls"));
        assert!(!enters(&paste("a\nb\n", true)));
        assert!(enters(&paste("a\nb", false)), "没有标记的，就是一次次回车");
        // 粘贴以后又按了一下；粘贴还没写完
        let mut both = paste("a\nb", true);
        both.push(b'\r');
        assert!(enters(&both));
        assert!(!enters(b"\x1b[200~a\rb"));
        assert!(!enters(&bytes("Alt+Enter", false).unwrap()));

        assert!(pastes_lines(&paste("a\nb", true)) && pastes_lines(b"\x1b[200~a\nb\x1b[201~"));
        assert!(!pastes_lines(&paste("ab", true)) && !pastes_lines(b"a\rb"));
    }

    #[test]
    fn 粘贴改成一行行敲() {
        let newline = bytes("alt+enter", false).unwrap();
        assert_eq!(newline, b"\x1b\r");
        let typed = |bytes: &[u8]| String::from_utf8(type_pastes(bytes, &newline)).unwrap();
        assert_eq!(
            typed(&paste("好\n的\n\n嗯\n", true)),
            "好\x1b\r的\x1b\r\x1b\r嗯\x1b\r"
        );
        assert_eq!(
            typed(b"\x1b[200~a\r\nb\nc\rd\x1b[201~"),
            "a\x1b\rb\x1b\rc\x1b\rd"
        );
        // 前后的按键照旧
        assert_eq!(
            typed(b"x\x1b[200~a\rb\x1b[201~\r\x1b[A"),
            "xa\x1b\rb\r\x1b[A"
        );
        assert_eq!(typed(b"\x1b[200~\x1b[201~"), "");
    }
}
