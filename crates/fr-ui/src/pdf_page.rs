//! 看 PDF 的那一页（仓库根的 `web/pdf`，pdf.js）：编在程序里（见 `build.rs`），由本机网页服务和 PDF 一起给
//! （[`crate::web_serve::pdf_url_for`]）。Windows 上文件页里嵌着看，Linux 上在浏览器里打开。
//!
//! PDF 是仓库里的，不一定信得过：这一页带着自己的安全策略（[`CSP`]），只跑自带的脚本，除了本机这个服务什么也不连。
//!
//! 自己编的开发版可以没有它（没装 Node）：[`bundled`] 是假，PDF 照旧画一张卡片，浏览器里打开的是文件本身。

use std::collections::BTreeMap;

use fr_core::pdf::{Setup, words};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Global, Hsla, Rgba};

use crate::settings::RepoEntry;
use crate::ui;

include!(concat!(env!("OUT_DIR"), "/pdf_assets.rs"));

pub(crate) const INDEX: &str = "index.html";
/// `wasm-unsafe-eval`：解几种图用的 WebAssembly
pub(crate) const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; \
     worker-src 'self'; connect-src 'self'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data: blob:; font-src 'self' data:; frame-ancestors 'none'; \
     base-uri 'none'; form-action 'none'";

/// 测试里定的有没有。
struct Pretend(bool);

impl Global for Pretend {}

/// 测试用：当成有（没有）这一页。
pub fn pretend(there: bool, cx: &mut App) {
    cx.set_global(Pretend(there));
}

/// 程序里带着这一页。
pub fn bundled(cx: &App) -> bool {
    (cx.try_global::<Pretend>()).map_or_else(included, |pretend| pretend.0)
}

/// 编译时有没有编进来（不管 [`pretend`]）。
pub fn included() -> bool {
    !ASSETS.is_empty()
}

/// 这一页的文件：内容，是不是 gzip 压过的。
pub(crate) fn asset(name: &str) -> Option<(&'static [u8], bool)> {
    let find = |name: &str| {
        let found = ASSETS.iter().find(|(path, _)| *path == name);
        found.map(|(_, bytes)| *bytes)
    };
    let packed = || find(&format!("{name}.gz")).map(|bytes| (bytes, true));
    find(name).map(|bytes| (bytes, false)).or_else(packed)
}

/// 页面用的配色、字体：`web/pdf/view.css` 开头那几个变量。
pub fn look(cx: &App) -> BTreeMap<String, String> {
    let (theme, tones) = (cx.theme(), ui::tones(cx));
    let colors = [
        ("--bg", theme.background),
        ("--fg", theme.foreground),
        ("--mute", theme.muted_foreground),
        ("--dim", tones.dim),
        ("--field", tones.card),
        ("--pop", theme.popover),
        ("--code", tones.sheet),
        ("--pri", theme.primary),
        ("--on", theme.primary_foreground),
        ("--act", theme.link),
        ("--sel", theme.list_active),
        ("--line", theme.border),
        ("--hov", theme.list_hover),
        ("--cur", tones.select_pop),
        ("--edge", tones.line_strong),
    ];
    let mut look: BTreeMap<String, String> = (colors.into_iter())
        .map(|(name, color)| (name.to_string(), css(color)))
        .collect();
    let font: String = (theme.font_family.chars())
        .filter(|c| !matches!(c, '"' | '\\' | ';' | '{' | '}'))
        .collect();
    look.insert("--ui".into(), format!("\"{font}\", system-ui, sans-serif"));
    look
}

fn css(color: Hsla) -> String {
    let color = Rgba::from(color);
    let part = |part: f32| (part.clamp(0., 1.) * 255.).round();
    let (r, g, b) = (part(color.r), part(color.g), part(color.b));
    format!("rgba({r}, {g}, {b}, {:.3})", color.a.clamp(0., 1.))
}

/// 打开仓库 `entry` 里的 `path` 用的配置；去哪取内容由网页服务填。
pub fn setup(entry: &RepoEntry, path: &str, cx: &App) -> Setup {
    Setup {
        url: String::new(),
        name: format!("{}/{path}", entry.path),
        dark: cx.theme().is_dark(),
        look: look(cx),
        words: words(),
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{ASSETS, INDEX, asset, css};
    use gpui_kit::hsla;

    #[test]
    fn 带着的话该有的都有() {
        if ASSETS.is_empty() {
            return;
        }
        assert!(asset(INDEX).is_some());
        for kind in [".js", ".mjs", ".css", ".wasm", ".bcmap"] {
            let has = |name: &str| name.trim_end_matches(".gz").ends_with(kind);
            assert!(ASSETS.iter().any(|(name, _)| has(name)), "没有 {kind}");
        }
        assert_eq!(asset("nothing.js"), None);
    }

    #[test]
    fn 颜色写成网页认的() {
        assert_eq!(css(hsla(0., 1., 0.5, 0.25)), "rgba(255, 0, 0, 0.250)");
    }
}
