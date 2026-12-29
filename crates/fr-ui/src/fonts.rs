//! 字体。
//!
//! 界面、对话视图的字体和字号（设置 → 外观）见 [`apply`]。
//!
//! 等宽字体：界面上要对齐的地方（提交号、差异、路径、终端）都用 [`mono`]。
//!
//! Windows 上就是 Consolas（每台都有）。Linux 上没有 Consolas，GPUI 找不到字体时退回比例字体，
//! 对不齐；启动时问 fontconfig 系统设的等宽字体（`fc-match monospace`），GPUI 认得就用它，不认得再
//! 从常见的几种里挑一个装着的。终端设置里写的字体这台电脑上没装时也退回它（[`usable`]）。

use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{OnceLock, RwLock};

use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::{App, Pixels, SharedString, px};

use crate::settings::{Settings, UI_SIZE};

/// 没初始化、什么都没找到时用的。
const DEFAULT: &str = if cfg!(windows) {
    "Consolas"
} else {
    "DejaVu Sans Mono"
};

/// Linux 上 fontconfig 给的那个 GPUI 不认得时，按先后试这些。
#[cfg_attr(windows, allow(dead_code))]
const CANDIDATES: [&str; 10] = [
    "DejaVu Sans Mono",
    "Noto Sans Mono",
    "Liberation Mono",
    "Ubuntu Sans Mono",
    "Ubuntu Mono",
    "Adwaita Mono",
    "Cascadia Mono",
    "Source Code Pro",
    "JetBrains Mono",
    "Hack",
];

/// 组件库的基准字号（rem）在界面字号是默认值时多大：界面上的字号都是照它定的
pub(crate) const BASE_REM: f32 = 16.;
/// 对话视图的正文在默认字号下多大
pub const CHAT_BODY: f32 = 14.;
/// 系统默认的界面字体（组件库认的名字）
const SYSTEM_UI: &str = ".SystemUIFont";
/// 没选界面字体时用的。Windows 上是 Segoe UI Variable（第五版照 T3 Code 定的，Windows 11 自带；
/// 没装时 GPUI 退回 Segoe UI，中文照旧由系统回落到微软雅黑），别处是系统默认的
const DEFAULT_UI: &str = if cfg!(windows) {
    "Segoe UI Variable Text"
} else {
    SYSTEM_UI
};

/// 对话视图的字是默认的几倍（f32 的位）
static CHAT_SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000);
/// 对话视图的字体；None 是跟随界面
static CHAT_FAMILY: RwLock<Option<SharedString>> = RwLock::new(None);

static MONO: OnceLock<String> = OnceLock::new();
/// 装着的字体（只在 Linux 上记）
static INSTALLED: OnceLock<HashSet<String>> = OnceLock::new();

/// 启动时、开窗口之前调一次。
pub fn init(cx: &App) {
    if cfg!(windows) {
        return;
    }
    let installed: HashSet<String> = cx.text_system().all_font_names().into_iter().collect();
    let mono = system_monospace()
        .into_iter()
        .chain(CANDIDATES.iter().map(|name| name.to_string()))
        .find(|name| installed.contains(name))
        .unwrap_or_else(|| DEFAULT.to_string());
    log::info!("Monospace font: {mono}");
    let _ = MONO.set(mono);
    let _ = INSTALLED.set(installed);
}

/// fontconfig 里 `monospace` 指的字体。
fn system_monospace() -> Option<String> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{family[0]}", "monospace"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let name = String::from_utf8(output.stdout).ok()?;
    let name = name.trim();
    (output.status.success() && !name.is_empty()).then(|| name.to_string())
}

/// 界面上用的等宽字体。
pub fn mono() -> &'static str {
    MONO.get().map(String::as_str).unwrap_or(DEFAULT)
}

/// 设置里选的字体：这台电脑上没装就换成 [`mono`]（只在 Linux 上查；Windows 上照旧交给 GPUI）。
pub fn usable(name: &str) -> &str {
    match INSTALLED.get() {
        Some(installed) if !installed.contains(name) => mono(),
        _ => name,
    }
}

/// 同 [`usable`]，界面字体没装时换成系统默认的。
fn usable_ui(name: &str) -> &str {
    match INSTALLED.get() {
        Some(installed) if !installed.contains(name) => SYSTEM_UI,
        _ => name,
    }
}

/// 界面字号是 `size` 时组件库的基准字号（rem）。
pub(crate) fn rem_for(size: u8) -> f32 {
    BASE_REM * f32::from(size) / f32::from(UI_SIZE)
}

/// 对话视图的正文多大：设了的用设的，没设的跟着界面字号按比例变。
pub(crate) fn chat_size(settings: &Settings) -> f32 {
    match settings.chat_font_size {
        Some(size) => f32::from(size),
        None => CHAT_BODY * f32::from(settings.ui_font_size) / f32::from(UI_SIZE),
    }
}

/// 把设置里界面、对话视图的字体和字号用上（启动时、设置变了、换了主题以后）。
///
/// 界面字号写进主题的基准字号（rem）：组件库、`text_sm` 这类按它算，界面上写死像素的字也换成了按它
/// 算（[`crate::ui::text_px`]），所以整个界面一起变。终端、代码另有字号，不跟着变。对话视图的字按
/// [`chat_px`] 算。
pub fn apply(settings: &Settings, cx: &mut App) {
    let rem = px(rem_for(settings.ui_font_size));
    let family = match settings.ui_font.trim() {
        "" => DEFAULT_UI,
        name => usable_ui(name),
    };
    let theme = cx.theme();
    if theme.font_size != rem || theme.font_family.as_ref() != family {
        Theme::update(cx, |theme| {
            theme.font_size = rem;
            theme.font_family = SharedString::from(family.to_string());
        });
    }
    let scale = chat_size(settings) / CHAT_BODY;
    CHAT_SCALE.store(scale.to_bits(), Ordering::Relaxed);
    let chat = match settings.chat_font.trim() {
        "" => None,
        name => Some(SharedString::from(usable_ui(name).to_string())),
    };
    *CHAT_FAMILY.write().unwrap() = chat;
}

/// 对话视图的字是默认的几倍。
pub fn chat_scale() -> f32 {
    f32::from_bits(CHAT_SCALE.load(Ordering::Relaxed))
}

/// 对话视图里默认字号下 `size` 像素的字现在多大。
pub fn chat_px(size: f32) -> Pixels {
    px(size * chat_scale())
}

/// 对话视图的字体；None 是跟随界面。
pub fn chat_family() -> Option<SharedString> {
    CHAT_FAMILY.read().unwrap().clone()
}

#[cfg(test)]
mod tests {
    use super::{chat_size, rem_for};
    use crate::settings::Settings;

    #[test]
    fn 界面字号按比例换成基准字号_对话视图没设时跟着变() {
        assert_eq!(rem_for(13), 16.);
        assert_eq!(rem_for(26), 32.);
        let mut settings = Settings::default();
        assert_eq!(chat_size(&settings), 14.);
        settings.ui_font_size = 26;
        assert_eq!(chat_size(&settings), 28.);
        settings.chat_font_size = Some(18);
        assert_eq!(chat_size(&settings), 18.);
    }
}
