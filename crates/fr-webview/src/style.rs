//! 没写样式的网页（插件转出来的多半是）照 Kuai 的样子显示；浏览器默认的是白底、衬线字。写了样式的
//! 原样显示；里面用了 `var(--desk)` 的（转出来的 Word，纸外面的底色）只补上这一个颜色。

use std::fmt::Write as _;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Hsla, Rgba};

/// 照哪个样子显示：主题的颜色、字体。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Look {
    pub(crate) dark: bool,
    /// 底色
    pub(crate) ground: Hsla,
    text: Hsla,
    muted: Hsla,
    line: Hsla,
    link: Hsla,
    /// 代码、表头的底色
    shade: Hsla,
    font: String,
    mono: String,
    /// 界面字号是默认的几倍
    pub(crate) zoom: f32,
}

impl Look {
    pub(crate) fn of(cx: &App) -> Self {
        let theme = cx.theme();
        Self {
            dark: theme.is_dark(),
            ground: theme.background,
            text: theme.foreground,
            muted: theme.muted_foreground,
            line: theme.border,
            link: theme.link,
            shade: theme.muted,
            font: theme.font_family.to_string(),
            mono: theme.mono_font_family.to_string(),
            zoom: fr_ui::ui::scale(cx),
        }
    }

    /// 纸外面的底色（网页端同一个算法）。
    fn desk(&self) -> Hsla {
        self.ground.blend(self.text.opacity(0.08))
    }
}

/// 网页自己没管颜色、字体。
pub(crate) fn is_plain(html: &str) -> bool {
    let html = html.to_ascii_lowercase();
    let styled = [
        "<style",
        "<link",
        "style=",
        "color=",
        "background=",
        "color-scheme",
    ];
    !styled.iter().any(|mark| html.contains(mark))
}

/// 自己写了样式、留着纸外面的底色给这边定的。
fn has_desk(html: &str) -> bool {
    html.contains("var(--desk")
}

/// 样子跟着主题变的：换了主题要重新载入。
pub(crate) fn follows(html: &str) -> bool {
    is_plain(html) || has_desk(html)
}

/// 网页没画出来之前、画不到的地方的底色。没写样式的随主题，别的和浏览器一样是白的。
pub(crate) fn ground(html: &str, look: &Look) -> Hsla {
    match (is_plain(html), has_desk(html)) {
        (true, _) => look.ground,
        (_, true) => look.desk(),
        _ => gpui_kit::white(),
    }
}

/// 给没写样式的网页加上 `look` 的样式。
pub(crate) fn dress(html: &str, look: &Look) -> String {
    let style = match (is_plain(html), has_desk(html)) {
        (true, _) => css(look),
        (_, true) => format!(":root{{--desk:{}}}", color(look.desk())),
        _ => return html.to_string(),
    };
    // 样式放在文档声明后面：放在前面，浏览器会按老网页的规矩排版。`<html>`、`<head>` 写在后面不要紧
    let body = html.trim_start_matches('\u{feff}').trim_start();
    let declared = body
        .get(..9)
        .is_some_and(|head| head.eq_ignore_ascii_case("<!doctype"));
    let (head, rest) = match body.find('>').filter(|_| declared) {
        Some(end) => body.split_at(end + 1),
        None => ("<!doctype html>", body),
    };
    format!("{head}<style>{style}</style>{rest}")
}

fn css(look: &Look) -> String {
    let scheme = if look.dark { "dark" } else { "light" };
    let (ground, text, muted) = (color(look.ground), color(look.text), color(look.muted));
    let (line, link, shade) = (color(look.line), color(look.link), color(look.shade));
    let (font, mono) = (name(&look.font), name(&look.mono));
    let mut out = String::new();
    let _ = write!(
        out,
        ":root{{color-scheme:{scheme}}}\
         html{{background:{ground};color:{text};\
         font:14px/1.65 {font},system-ui,sans-serif;overflow-wrap:break-word}}\
         body{{margin:0;padding:20px 36px}}\
         a{{color:{link}}}\
         h1,h2,h3,h4,h5,h6{{margin:1.2em 0 .5em;line-height:1.35}}\
         h1{{font-size:1.6em}}h2{{font-size:1.35em}}h3{{font-size:1.15em}}h4,h5,h6{{font-size:1em}}\
         body>:first-child{{margin-top:0}}\
         code,kbd,pre,samp{{font-family:{mono},monospace;font-size:.93em}}\
         pre{{padding:10px 14px;border-radius:8px;background:{shade};overflow:auto}}\
         table{{border-collapse:collapse}}\
         th,td{{padding:5px 10px;border:1px solid {line};text-align:left}}\
         th{{background:{shade}}}\
         blockquote{{margin:1em 0;padding-left:12px;border-left:3px solid {line};color:{muted}}}\
         hr{{border:0;border-top:1px solid {line}}}\
         img{{max-width:100%}}"
    );
    out
}

fn color(color: Hsla) -> String {
    let color = Rgba::from(color);
    let byte = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    let (r, g, b) = (byte(color.r), byte(color.g), byte(color.b));
    format!("rgba({r},{g},{b},{:.3})", color.a)
}

/// 字体名写进样式：只留字体名里会有的字符。
fn name(font: &str) -> String {
    let font: String = (font.chars())
        .filter(|c| c.is_alphanumeric() || " -_.".contains(*c))
        .collect();
    format!("\"{font}\"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::hsla;

    fn look() -> Look {
        Look {
            dark: true,
            ground: hsla(0., 0., 0.1, 1.),
            text: hsla(0., 0., 0.9, 1.),
            muted: hsla(0., 0., 0.6, 1.),
            line: hsla(0., 0., 1., 0.1),
            link: hsla(0.6, 1., 0.7, 1.),
            shade: hsla(0., 0., 0.2, 1.),
            font: "Segoe UI\"}</style>".into(),
            mono: "Consolas".into(),
            zoom: 1.,
        }
    }

    #[test]
    fn 写了样式的原样() {
        for html in [
            "<style>p{color:red}</style><p>a",
            "<p STYLE=\"color:red\">a",
            "<body bgcolor=white>a",
            "<link rel=stylesheet href=a.css>",
            "<meta name=color-scheme content=dark>",
        ] {
            assert!(!is_plain(html), "{html}");
            assert_eq!(dress(html, &look()), html);
        }
        assert!(is_plain("<h1>报告</h1><table><tr><td>1</table>"));
    }

    #[test]
    fn 样式加在文档声明后面() {
        let html = dress("\n<!DOCTYPE html>\n<html><p>a", &look());
        assert!(html.starts_with("<!DOCTYPE html><style>"), "{html}");
        assert!(html.ends_with("</style>\n<html><p>a"), "{html}");
        // 没写声明的补上，不然按老网页的规矩排版
        let html = dress("<p>a", &look());
        assert!(html.starts_with("<!doctype html><style>"), "{html}");
        // 不在字的中间切开
        assert!(dress("四个汉字", &look()).ends_with("</style>四个汉字"));
        assert!(dress("", &look()).ends_with("</style>"));
    }

    #[test]
    fn 留着纸外面底色的只补上它() {
        let html = "<!doctype html><style>body{background:var(--desk,#fff)}</style><p>a";
        let dressed = dress(html, &look());
        assert!(dressed.starts_with("<!doctype html><style>:root{--desk:"));
        assert!(dressed.ends_with("}</style><style>body{background:var(--desk,#fff)}</style><p>a"));
        assert!(follows(html) && !follows("<style>p{}</style>"));
    }

    #[test]
    fn 字体名里的符号带不出样式() {
        let css = css(&look());
        assert!(css.contains("\"Segoe UIstyle\""), "{css}");
        assert!(!css.contains("</style>"));
    }
}
