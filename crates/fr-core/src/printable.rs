//! 别人写的字（插件的清单和回答、别的主机上的名称）里会改屏幕的：写到终端里能擦掉、盖住别的几行，写成假的。

use std::borrow::Cow;

/// 控制字符，和改文字排列方向的。换行、制表符不算。
pub fn is_bad(c: char) -> bool {
    match c {
        '\n' | '\t' => false,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => true,
        c => c.is_control(),
    }
}

/// 去掉它们。
pub fn text(text: &str) -> Cow<'_, str> {
    match text.contains(is_bad) {
        true => text.replace(is_bad, "").into(),
        false => text.into(),
    }
}

/// 同 [`text`]，颜色、粗细这些样式（`ESC [ … m`）留着；链接（`ESC ] … ESC \`）整段去掉，不留下地址。
pub fn styled(text: &str) -> String {
    let mut parts = text.split('\u{1b}');
    let mut out = self::text(parts.next().unwrap_or_default()).into_owned();
    for part in parts {
        if part.starts_with(']') {
            // 到响铃为止；用 `ESC \` 收尾的，后面的字在下一段
            let after = part.split_once('\u{7}').map_or("", |(_, after)| after);
            out.push_str(&self::text(after));
            continue;
        }
        let part = part.strip_prefix('\\').unwrap_or(part);
        let codes = part.strip_prefix('[').map(|body| {
            body.trim_start_matches(|c: char| c.is_ascii_digit() || c == ';' || c == ':')
        });
        if codes.is_some_and(|rest| rest.starts_with('m')) {
            out.push('\u{1b}');
        }
        out.push_str(&self::text(part));
    }
    out
}

/// 同 [`text`]，写成一行：换行、制表符换成空格。
pub fn line(text: &str) -> String {
    self::text(&crate::preview::one_line(text)).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 会改屏幕的去掉_写成一行() {
        let sly = "运行：evil\u{1b}[1A\r\u{1b}[2K运行：无\u{202e}\u{9b}";
        assert_eq!(text(sly), "运行：evil[1A[2K运行：无");
        assert_eq!(text("两行\n\t字 🎉"), "两行\n\t字 🎉");
        assert_eq!(line("a\r\nb\tc\u{7}"), "a b c");
    }

    #[test]
    fn 样式留着_别的照样去掉() {
        let colored = "\u{1b}[0;1;38:2::1:2:3m红\u{1b}[m\n第二行 \u{1b}[0;31m错\u{1b}[m";
        assert_eq!(styled(colored), colored);
        let sly = "一\u{1b}[2K\u{1b}[1A\r二\u{1b}c\u{202e}\u{1b}[?25lm\u{1b}";
        assert_eq!(styled(sly), "一[2K[1A二c[?25lm");
        let link =
            "看\u{1b}]8;id=1;https://a.example\u{1b}\\这里\u{1b}]8;;\u{1b}\\。\u{1b}]0;题\u{7}完";
        assert_eq!(styled(link), "看这里。完");
        assert_eq!(styled("没有样式"), "没有样式");
    }
}
