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
}
