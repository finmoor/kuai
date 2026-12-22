//! 装得上、但多半写错了的：清单里不认得的项、用不了的图标。`kuai plugin check` 和开发模式提醒这几样。

use std::path::Path;

use fr_core::i18n::tr;
use fr_core::tf;
use fr_plugin::manifest::Manifest;

use super::plugins::ICON;

/// 目录里的插件写错了的几样，写成给人看的。
pub fn wrong(dir: &Path, manifest: &Manifest) -> Vec<String> {
    let text = std::fs::read_to_string(dir.join("plugin.toml")).unwrap_or_default();
    let mut found: Vec<String> = Manifest::unread(&text)
        .into_iter()
        .map(|key| tf!("清单中有无法识别的项：{key}", key))
        .collect();
    let mut icons: Vec<&str> = Vec::new();
    for head in manifest.heads() {
        if head.icon.is_empty() || icons.contains(&head.icon) {
            continue;
        }
        icons.push(head.icon);
        let why = match super::tree::read(dir, head.icon, ICON) {
            Ok(text) if text.contains("<svg") => continue,
            Ok(_) => tr("不是 SVG 文件").to_string(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => tr("文件不存在").to_string(),
            Err(err) => err.to_string(),
        };
        found.push(tf!("无法使用图标 {file}：{why}", file = head.icon, why));
    }
    found
}

/// 不是错、但这里看不到的：这台主机的系统上没有的，只在几端有的。
pub fn hidden(manifest: &Manifest) -> Vec<String> {
    let mut found = Vec::new();
    for head in manifest.heads() {
        let what = format!("[[{}]] {}", head.kind, head.id);
        if !fr_plugin::manifest::fits(head.os) {
            let os: Vec<&str> = head.os.iter().map(|os| os.id()).collect();
            found.push(tf!(
                "{what}：仅用于 {os} 主机",
                what,
                os = os.join(tr("、"))
            ));
        } else if !head.clients.is_empty() {
            let clients: Vec<&str> = head.clients.iter().map(|one| one.id()).collect();
            let clients = clients.join(tr("、"));
            found.push(tf!("{what}：仅在 {clients} 中可用", what, clients));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 写错的键_用不了的图标说得出_别的系统才有的另说() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let dir = std::env::temp_dir().join(format!("kuaid-lint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let other = if cfg!(windows) { "linux" } else { "windows" };
        let text = format!(
            "protocol = {}\nname = \"a\"\nversion = \"1\"\nrun = [\"a\"]\nneed = \"x\"\n\
             [[preview]]\nid = \"one\"\nextensions = [\"a\"]\nicon = \"no.svg\"\nos = [\"{other}\"]\n\
             [[preview]]\nid = \"two\"\nextensions = [\"b\"]\nicon = \"text.svg\"\nclients = [\"web\"]\n\
             [[preview]]\nid = \"three\"\nextensions = [\"c\"]\nicon = \"big.svg\"\n\
             [[preview]]\nid = \"four\"\nextensions = [\"d\"]\nicon = \"good.svg\"\n",
            fr_plugin::PROTOCOL
        );
        std::fs::write(dir.join("plugin.toml"), &text).unwrap();
        std::fs::write(dir.join("text.svg"), "hello").unwrap();
        std::fs::write(
            dir.join("big.svg"),
            format!("<svg>{}</svg>", " ".repeat(40_000)),
        )
        .unwrap();
        std::fs::write(dir.join("good.svg"), "<svg/>").unwrap();
        let manifest = Manifest::parse(&text).unwrap();
        assert_eq!(
            wrong(&dir, &manifest),
            [
                "清单中有无法识别的项：need",
                "无法使用图标 no.svg：文件不存在",
                "无法使用图标 text.svg：不是 SVG 文件",
                "无法使用图标 big.svg：超过 32 KB",
            ]
        );
        assert_eq!(
            hidden(&manifest),
            [
                format!("[[preview]] one：仅用于 {other} 主机"),
                "[[preview]] two：仅在 web 中可用".to_string(),
            ]
        );
    }
}
