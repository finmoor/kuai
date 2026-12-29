//! 看 PDF 的那一页（仓库根的 `web/pdf`）要的东西。页面自己不带文字、配色，由打开它的一方写在网址的 `#` 后面。

use std::collections::BTreeMap;

use serde::Serialize;

use crate::i18n::{tr, trc};

/// 写在网址后面的，页面里叫 `Setup`。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Setup {
    /// 去哪取内容；没有的是问外面那一页要（网页版）
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// 记住看到哪用的名字：同一个文件写一样的
    pub name: String,
    pub dark: bool,
    /// CSS 变量名 → 值，照 `web/pdf/view.css` 开头那几个
    pub look: BTreeMap<String, String>,
    pub words: BTreeMap<&'static str, &'static str>,
}

impl Setup {
    /// `#` 后面的那一截。
    pub fn hash(&self) -> String {
        let text = serde_json::to_string(self).unwrap_or_default();
        text.bytes().fold(String::new(), |mut out, byte| {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(byte as char);
                }
                _ => out.push_str(&format!("%{byte:02X}")),
            }
            out
        })
    }
}

/// 页面上的字：键是页面里用的名字（多半是按钮的 `data-do`）。
pub fn words() -> BTreeMap<&'static str, &'static str> {
    BTreeMap::from([
        ("outline", tr("大纲")),
        ("thumbs", tr("缩略图")),
        ("side", tr("大纲")),
        ("shut", tr("关闭")),
        ("less", tr("缩小")),
        ("more", trc("图片", "放大")),
        ("fit", tr("适合宽度")),
        ("turn", tr("向右旋转")),
        ("page", tr("页码")),
        ("find", tr("查找")),
        ("needle", tr("查找…")),
        ("prev", tr("上一处")),
        ("next", tr("下一处")),
        ("nothing", tr("没有匹配的内容")),
        ("none", tr("此 PDF 没有大纲")),
        ("locked", tr("此 PDF 需要密码")),
        ("wrong", tr("密码不正确")),
        ("password", tr("密码")),
        ("open", tr("打开")),
        ("failed", tr("无法显示此 PDF")),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 页面脚本里 `say("…")`、按钮的名字，这里都要有。
    #[test]
    fn 页面用到的字都给了() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/pdf/");
        let script = std::fs::read_to_string(format!("{root}main.ts")).unwrap();
        let words = words();
        let said = script.split("say(\"").skip(1);
        let said = said.map(|rest| rest.split('"').next().unwrap());
        for name in said {
            assert!(words.contains_key(name), "没给 {name}");
        }
        for (name, text) in &words {
            assert!(!text.is_empty() && !text.contains('|'), "{name}：{text}");
            assert!(script.contains(name), "没用到 {name}");
        }
    }

    #[test]
    fn 写在网址后面的_解得回来() {
        let setup = Setup {
            name: "docs/手册 1.pdf".into(),
            dark: true,
            words: words(),
            ..Setup::default()
        };
        let hash = setup.hash();
        assert!(hash.is_ascii() && !hash.contains([' ', '#', '"', '&']));
        let mut bytes = Vec::new();
        let mut rest = hash.bytes();
        while let Some(byte) = rest.next() {
            bytes.push(match byte {
                b'%' => {
                    let hex = [rest.next().unwrap(), rest.next().unwrap()];
                    u8::from_str_radix(std::str::from_utf8(&hex).unwrap(), 16).unwrap()
                }
                byte => byte,
            });
        }
        let back: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back["name"], "docs/手册 1.pdf");
        assert_eq!(back["dark"], true);
        assert!(back.get("url").is_none());
    }
}
