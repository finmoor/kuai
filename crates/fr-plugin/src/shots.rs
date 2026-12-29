//! 插件源里各个插件的配图：索引 `shots/<插件名>/shots.toml`，图和它放在一起。写法见 `plugins/docs/shots.md`。

use fr_core::i18n::tr;
use fr_core::library::{Picture, SHOTS_MAX, Shot};
use fr_core::{picture, printable, tf};
use serde::Deserialize;

/// 索引的文件名
pub const INDEX: &str = "shots.toml";

/// 整份索引：列在前面的先画，头一张是封面。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Index {
    pub shot: Vec<ShotDef>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ShotDef {
    /// 图的文件名：和索引在同一个目录里
    pub file: String,
    /// 界面不是中文时用的图；不写用 `file`
    pub file_en: String,
    /// 一句说明
    pub text: String,
    pub text_en: String,
    /// 宽、高（像素）：图没到之前照它留地方
    pub size: [u32; 2],
    /// `file_en` 的；不写和 `size` 一样
    pub size_en: [u32; 2],
}

impl ShotDef {
    /// 写了的各张图：文件名、写的宽高。
    pub fn files(&self) -> Vec<(&str, [u32; 2])> {
        let en = match self.size_en {
            [0, 0] => self.size,
            size => size,
        };
        let mut files = vec![(self.file.as_str(), self.size)];
        if !self.file_en.is_empty() {
            files.push((&self.file_en, en));
        }
        files
    }
}

impl Index {
    pub fn parse(text: &str) -> Result<Index, String> {
        toml::from_str(text).map_err(|err| err.to_string())
    }

    /// 写了而没人看的键（[`crate::unread`]）：多半是写错了名字。
    pub fn unread(text: &str) -> Vec<String> {
        (toml::from_str::<serde_json::Value>(text).ok())
            .and_then(|value| crate::unread::unread::<Index>(&value).ok())
            .unwrap_or_default()
    }

    /// 插件库里列的：`id` 是目录里某个文件的内容编号，没有这个文件的是 None，所以指到别处的都不算。用不了的
    /// 不列，原因放进 `wrong`；只有英文那张用不了的，用中文的。
    pub fn listed(
        &self,
        id: impl Fn(&str) -> Option<String>,
        wrong: &mut Vec<String>,
    ) -> Vec<Shot> {
        if self.shot.len() > SHOTS_MAX {
            wrong.push(tf!("最多 {count} 张配图", count = SHOTS_MAX));
        }
        let mut shots = Vec::new();
        for (at, def) in self.shot.iter().take(SHOTS_MAX).enumerate() {
            let mut pictures = def.files().into_iter().map(|(file, [width, height])| {
                let made = match (picture::mime_of(file), id(file)) {
                    (None, _) => Err(tr("不支持的图片格式").to_string()),
                    (_, None) => Err(tr("文件不存在").to_string()),
                    (Some(mime), Some(id)) => Ok(Picture {
                        id,
                        mime: mime.to_string(),
                        width,
                        height,
                    }),
                };
                let label = match file {
                    "" => format!("shot[{at}].file"),
                    file => file.to_string(),
                };
                made.map_err(|err| wrong.push(format!("{label}{}{err}", tr("："))))
                    .ok()
            });
            let (image, en) = (pictures.next().flatten(), pictures.next().flatten());
            if let Some(image) = image {
                shots.push(Shot {
                    image,
                    text: printable::line(def.text.trim()),
                    text_en: printable::line(def.text_en.trim()),
                    en,
                });
            }
        }
        shots
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(text: &str, have: &[&str]) -> (Vec<Shot>, Vec<String>) {
        let mut wrong = Vec::new();
        let id = |file: &str| have.contains(&file).then(|| format!("<{file}>"));
        let shots = Index::parse(text).unwrap().listed(id, &mut wrong);
        (shots, wrong)
    }

    #[test]
    fn 中英文各一份_没写的用中文的() {
        let text = r#"
[[shot]]
file = "list.webp"
file_en = "list.en.webp"
text = "合并请求列表"
text_en = "Pull requests"
size = [1280, 800]

[[shot]]
file = "open.png"
"#;
        let (shots, wrong) = listed(text, &["list.webp", "list.en.webp", "open.png"]);
        assert_eq!(wrong, Vec::<String>::new());
        let en = shots[0].en.as_ref().unwrap();
        assert_eq!(
            (en.id.as_str(), en.width, en.height),
            ("<list.en.webp>", 1280, 800)
        );
        assert_eq!(shots[0].image.mime, "image/webp");
        assert_eq!(shots[0].text_en, "Pull requests");
        assert!(shots[1].en.is_none() && shots[1].image.width == 0);
    }

    #[test]
    fn 用不了的不列_写明是哪个() {
        let text = r#"
shot = [
  { file = "../../plugins/x/main.js" },
  { file = "../a.png" },
  { file = "sub/a.png" },
  { file = "a.svg" },
  { },
  { file = "a.png", file_en = "gone.png", text = "一\n行" },
]
"#;
        let (shots, wrong) = listed(text, &["a.png", "a.svg"]);
        assert_eq!(shots.len(), 1);
        assert!(shots[0].en.is_none());
        assert!(!shots[0].text.contains('\n'), "{:?}", shots[0].text);
        assert_eq!(wrong.len(), 6, "{wrong:?}");
        assert!(wrong[4].starts_with("shot[4].file："), "{wrong:?}");
        assert!(wrong[5].starts_with("gone.png："), "{wrong:?}");
    }

    #[test]
    fn 太多的只要前几张_写错的读不了() {
        let many = "[[shot]]\nfile = \"a.png\"\n".repeat(SHOTS_MAX + 1);
        let (shots, wrong) = listed(&many, &["a.png"]);
        assert_eq!((shots.len(), wrong.len()), (SHOTS_MAX, 1));
        assert!(Index::parse("[[shot]]\nfile = 1\n").is_err());
        assert!(Index::parse("[[shot]\n").is_err());
        assert_eq!(
            Index::unread("[[shot]]\nfile = \"a.png\"\ntxt = \"x\"\n"),
            ["shot[0].txt"]
        );
    }
}
