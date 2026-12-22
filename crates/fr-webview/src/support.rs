//! 能不能在 Kuai 里显示网页，浏览器的数据放哪。

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};

use crate::page;

/// 这台电脑上能不能显示：查过一次就记着。
#[derive(Default)]
struct Support {
    found: Option<bool>,
    /// 测试里定的
    forced: Option<bool>,
}

impl Global for Support {}

/// 能不能在 Kuai 里显示网页：Windows 上装了 WebView2 运行库（Windows 11 自带）。
///
/// [`crate::WebView`] 自己会看，不能显示时写明原因、给「在浏览器中打开」；有别的显示办法的先问一声。
pub fn available(cx: &mut App) -> bool {
    let support = cx.default_global::<Support>();
    support
        .forced
        .unwrap_or_else(|| *support.found.get_or_insert_with(page::installed))
}

/// 上次没有的再查一次。
pub(crate) fn look_again(cx: &mut App) {
    let support = cx.default_global::<Support>();
    support.found = support.found.filter(|found| *found);
}

/// 测试里当作有、没有。
pub fn pretend(available: bool, cx: &mut App) {
    cx.default_global::<Support>().forced = Some(available);
}

/// 浏览器放数据的目录。各份设置各用各的，和本机 kuaid 的主目录一样分。
pub fn data_dir() -> PathBuf {
    let env = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    dir_for(env("FR_SETTINGS"), env("LOCALAPPDATA"))
}

fn dir_for(settings: Option<OsString>, local: Option<OsString>) -> PathBuf {
    let Some(settings) = settings else {
        let local = local.map_or_else(std::env::temp_dir, PathBuf::from);
        return local.join("kuai").join("webview");
    };
    let settings = Path::new(&settings);
    let dir = settings.parent().map(Path::to_path_buf).unwrap_or_default();
    match settings.file_stem().and_then(|stem| stem.to_str()) {
        None | Some("settings") => dir.join("webview"),
        Some(stem) => dir.join(format!("webview-{stem}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 各份设置各用各的目录() {
        let local = || Some(OsString::from("local"));
        let dir = |settings: &Path| dir_for(Some(settings.into()), local());
        let base = Path::new("t");
        assert_eq!(
            dir_for(None, local()),
            Path::new("local").join("kuai").join("webview")
        );
        assert_eq!(dir(&base.join("settings.json")), base.join("webview"));
        assert_eq!(dir(&base.join("b.json")), base.join("webview-b"));
    }
}
