//! 按键变成发给终端里程序的字节（xterm 的那一套转义序列）。
//!
//! 只管「不是直接打字」的键：回车、方向键、功能键、Ctrl 和 Alt 的组合。普通的字（包括输入法
//! 上屏的）不经过这里，由系统当文字送进来。

use alacritty_terminal::term::TermMode;
use gpui_kit::Keystroke;

/// 滚轮交给谁。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WheelTarget {
    /// 程序要了鼠标（Claude Code、开了鼠标的 vim、htop）：照实报给它，它自己翻
    Report,
    /// 全屏的程序没要鼠标（less、vim）：没有可以往回翻的输出，当上下键
    Arrows,
    /// 翻终端记着的输出
    Scrollback,
}

/// 按着 Shift 总是翻终端记着的输出，不交给程序（和 Windows 终端一样）。
pub(crate) fn wheel_target(mode: TermMode, shift: bool) -> WheelTarget {
    if shift {
        WheelTarget::Scrollback
    } else if mode.intersects(TermMode::MOUSE_MODE) {
        WheelTarget::Report
    } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
        WheelTarget::Arrows
    } else {
        WheelTarget::Scrollback
    }
}

/// 这个按键要发的字节；`None` 表示不是这里管的（普通打字，或者只按了修饰键），见
/// [`fr_core::keys::encode`]。`app_cursor`：程序把方向键切到了「应用模式」。
pub(crate) fn encode(keystroke: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let mods = &keystroke.modifiers;
    if mods.platform {
        return None;
    }
    let press = fr_core::keys::Press {
        key: keystroke.key.clone(),
        ctrl: mods.control,
        alt: mods.alt,
        shift: mods.shift,
        typed: keystroke.key_char.clone().filter(|typed| !typed.is_empty()),
    };
    fr_core::keys::encode(&press, app_cursor)
}

/// 用户敲的 `typed` 按终端现在的模式 `mode` 编成写给程序的字节：粘贴看括号粘贴，方向键看应用模式。
/// 编不出来的（这个终端不收的键）是 None。
pub(crate) fn encode_typed(typed: &super::Typed, mode: TermMode) -> Option<Vec<u8>> {
    match typed {
        super::Typed::Paste(text) => Some(paste(text, mode.contains(TermMode::BRACKETED_PASTE))),
        super::Typed::Key(keystroke) => encode(keystroke, mode.contains(TermMode::APP_CURSOR)),
        super::Typed::Bytes(bytes) => Some(bytes.clone()),
    }
}

/// 滚一格滚轮报给要了鼠标的程序的字节（见 [`mouse_report`]）：上 64、下 65。
pub(crate) fn wheel_report(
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
pub(crate) fn mouse_report(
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

pub(crate) use fr_core::keys::paste;

#[cfg(test)]
mod tests {
    use super::{WheelTarget, encode, encode_typed, mouse_report, wheel_report, wheel_target};

    #[test]
    fn 按键_松开_拖动报给要了鼠标的程序() {
        // SGR（opencode、Claude Code、vim 用的）：松开用小写 m，按的是哪个键照写
        let sgr = |button, release, col, row| {
            String::from_utf8(mouse_report(button, release, col, row, true, false).unwrap())
                .unwrap()
        };
        assert_eq!(sgr(0, false, 9, 4), "\x1b[<0;10;5M");
        assert_eq!(sgr(0, true, 9, 4), "\x1b[<0;10;5m");
        assert_eq!(sgr(2, false, 0, 0), "\x1b[<2;1;1M");
        // 按着左键拖、什么都没按地挪（要了全部移动的程序才报）、按着 Ctrl 点
        assert_eq!(sgr(32, false, 11, 4), "\x1b[<32;12;5M");
        assert_eq!(sgr(35, false, 11, 4), "\x1b[<35;12;5M");
        assert_eq!(sgr(16, false, 3, 3), "\x1b[<16;4;4M");
        // 最早的写法：松开不分哪个键，是 3，修饰键照带
        assert_eq!(
            mouse_report(0, false, 0, 0, false, false).unwrap(),
            b"\x1b[M\x20\x21\x21"
        );
        assert_eq!(
            mouse_report(2, true, 0, 0, false, false).unwrap(),
            b"\x1b[M\x23\x21\x21"
        );
        assert_eq!(
            mouse_report(16 + 1, true, 0, 0, false, false).unwrap(),
            b"\x1b[M\x33\x21\x21"
        );
    }
    use alacritty_terminal::term::TermMode;
    use gpui_kit::Keystroke;

    #[test]
    fn 滚轮交给谁() {
        // 「滚轮当上下键」终端一开始就开着；Claude Code 切到备用屏，又要了鼠标（SGR 写法）。
        // 以前只看备用屏，滚轮成了上下键，Claude Code 提示「Scroll wheel is sending arrow keys」
        let claude = TermMode::ALT_SCREEN
            | TermMode::ALTERNATE_SCROLL
            | TermMode::MOUSE_REPORT_CLICK
            | TermMode::MOUSE_DRAG
            | TermMode::SGR_MOUSE;
        assert_eq!(wheel_target(claude, false), WheelTarget::Report);
        // 按着 Shift：翻终端记着的输出
        assert_eq!(wheel_target(claude, true), WheelTarget::Scrollback);
        // less、没开鼠标的 vim：上下键
        let less = TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL;
        assert_eq!(wheel_target(less, false), WheelTarget::Arrows);
        // 主屏上的程序要了鼠标（只跟踪移动的也算）
        assert_eq!(
            wheel_target(TermMode::MOUSE_MOTION, false),
            WheelTarget::Report
        );
        // 普通的命令行
        assert_eq!(
            wheel_target(TermMode::ALTERNATE_SCROLL, false),
            WheelTarget::Scrollback
        );
    }

    #[test]
    fn 滚轮报给要了鼠标的程序() {
        // SGR（Claude Code、vim 用的）：上 64、下 65，坐标从 1 起
        let sgr = |up, col, row, extra| wheel_report(up, col, row, extra, true, false).unwrap();
        assert_eq!(sgr(true, 0, 0, 0), b"\x1b[<64;1;1M");
        assert_eq!(sgr(false, 79, 23, 0), b"\x1b[<65;80;24M");
        assert_eq!(sgr(true, 4, 2, 16), b"\x1b[<80;5;3M");
        // 最早的写法：每个数加 32 成一个字节，超过 223 表示不了
        assert_eq!(
            wheel_report(true, 0, 0, 0, false, false).unwrap(),
            b"\x1b[M\x60\x21\x21"
        );
        assert_eq!(
            wheel_report(false, 222, 0, 0, false, false).unwrap()[4],
            255
        );
        assert_eq!(wheel_report(false, 223, 0, 0, false, false), None);
        // UTF-8 坐标：大的坐标用两个字节
        assert_eq!(
            wheel_report(false, 299, 0, 0, false, true).unwrap(),
            b"\x1b[M\x61\xc5\x8c\x21"
        );
    }

    fn send(source: &'static str) -> Option<String> {
        let keystroke = Keystroke::parse(source).unwrap();
        encode(&keystroke, false).map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn 常用的键() {
        assert_eq!(send("enter").as_deref(), Some("\r"));
        assert_eq!(send("shift-enter").as_deref(), Some("\x1b\r"));
        assert_eq!(send("tab").as_deref(), Some("\t"));
        assert_eq!(send("shift-tab").as_deref(), Some("\x1b[Z"));
        assert_eq!(send("backspace").as_deref(), Some("\x7f"));
        assert_eq!(send("escape").as_deref(), Some("\x1b"));
        assert_eq!(send("up").as_deref(), Some("\x1b[A"));
        assert_eq!(send("ctrl-right").as_deref(), Some("\x1b[1;5C"));
        assert_eq!(send("shift-home").as_deref(), Some("\x1b[1;2H"));
        assert_eq!(send("delete").as_deref(), Some("\x1b[3~"));
        assert_eq!(send("pageup").as_deref(), Some("\x1b[5~"));
        assert_eq!(send("f1").as_deref(), Some("\x1bOP"));
        assert_eq!(send("f5").as_deref(), Some("\x1b[15~"));
        assert_eq!(send("shift-f5").as_deref(), Some("\x1b[15;2~"));
    }

    #[test]
    fn 同时输入时各终端按自己的模式编() {
        use super::super::Typed;
        let paste = Typed::Paste("a\nb".into());
        assert_eq!(
            encode_typed(&paste, TermMode::BRACKETED_PASTE).unwrap(),
            b"\x1b[200~a\nb\x1b[201~"
        );
        assert_eq!(
            encode_typed(&paste, TermMode::empty()).unwrap(),
            b"a\rb",
            "没开括号粘贴：换行变回车"
        );
        let up = Typed::Key(Keystroke::parse("up").unwrap());
        assert_eq!(encode_typed(&up, TermMode::APP_CURSOR).unwrap(), b"\x1bOA");
        assert_eq!(encode_typed(&up, TermMode::empty()).unwrap(), b"\x1b[A");
        let raw = Typed::Bytes(b"x".to_vec());
        assert_eq!(encode_typed(&raw, TermMode::BRACKETED_PASTE).unwrap(), b"x");
    }

    #[test]
    fn 方向键的应用模式() {
        let up = Keystroke::parse("up").unwrap();
        assert_eq!(encode(&up, true).unwrap(), b"\x1bOA");
        // 带修饰键时不分模式
        let ctrl_up = Keystroke::parse("ctrl-up").unwrap();
        assert_eq!(encode(&ctrl_up, true).unwrap(), b"\x1b[1;5A");
    }

    #[test]
    fn ctrl和alt的组合() {
        assert_eq!(send("ctrl-c").as_deref(), Some("\x03"));
        assert_eq!(send("ctrl-w").as_deref(), Some("\x17"));
        assert_eq!(send("ctrl-[").as_deref(), Some("\x1b"));
        assert_eq!(send("ctrl-space").as_deref(), Some("\0"));
        assert_eq!(send("alt-b").as_deref(), Some("\x1bb"));
        assert_eq!(send("alt-backspace").as_deref(), Some("\x1b\x7f"));
        assert_eq!(send("ctrl-alt-c").as_deref(), Some("\x1b\x03"));
    }

    #[test]
    fn 普通打字不归这里管() {
        assert_eq!(send("a"), None);
        assert_eq!(send("shift-a"), None);
        assert_eq!(send("space"), None);
        assert_eq!(send("1"), None);
    }
}
