//! 对话里发的图片。终端那条路只能过文字：图片存到 `~/.kuai/drop/`（[`crate::files`]，过期自己清），
//! 路径接在这句话后面贴进输入框，程序自己去读。
//!
//! - 有的程序把贴进去的图片路径换成附件（Claude Code 的 `[Image #1]`）：记录里是图本身，由 agent
//!   实现给（`records.image`）。
//! - 照原样当字留着的（Codex）：记录里这句话末尾是那几行路径。显示时收成图（[`lift`]），不显示路径。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use fr_core::agent::{Body, Image, Item, NewImage};
use fr_core::i18n::tr;
use fr_core::protocol::ApiError;

/// 存下来的图片叫 `kuai-img-<毫秒>-<第几张>.<后缀>`
const PREFIX: &str = "kuai-img-";
/// 收成的图的编号：`drop:<文件名>`
const DROPPED: &str = "drop:";

fn dir() -> PathBuf {
    crate::files::default_dir()
}

fn mime_of(name: &str) -> Option<&'static str> {
    Some(match name.rsplit_once('.')?.1 {
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    })
}

/// 发来的一张图：解出来的内容和存盘用的扩展名。数据坏了、太大、格式不认的报错。
fn decode(image: &NewImage) -> Result<(Vec<u8>, &'static str)> {
    let bytes = fr_core::b64::decode(&image.data).context(tr("图片数据无效"))?;
    if bytes.len() > fr_core::agent::IMAGE_MAX {
        bail!(tr("图片过大"));
    }
    let ext = match image.mime.as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => bail!(tr("不支持的图片格式")),
    };
    Ok((bytes, ext))
}

/// 存这几张图，给它们在这台主机上的路径（贴进终端的写法）。
pub fn save(images: &[NewImage]) -> Result<Vec<String>> {
    let dir = dir();
    let mut paths = Vec::new();
    for (nth, image) in images.iter().enumerate() {
        let (bytes, ext) = decode(image)?;
        std::fs::create_dir_all(&dir)?;
        let stamp = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH))
            .map_or(0, |since| since.as_millis());
        let path = dir.join(format!("{PREFIX}{stamp}-{nth}.{ext}"));
        std::fs::write(&path, bytes)?;
        paths.push(path.to_string_lossy().into_owned());
    }
    Ok(paths)
}

/// 这句话连同图片的路径：路径一行一个，接在后面。
pub fn with_paths(text: &str, paths: &[String]) -> String {
    match (text.is_empty(), paths.is_empty()) {
        (_, true) => text.to_string(),
        (true, false) => paths.join("\n"),
        (false, false) => format!("{text}\n\n{}", paths.join("\n")),
    }
}

/// 这一行是不是存下来的一张图的路径：给文件名。
fn dropped_name(line: &str, dir: &Path) -> Option<String> {
    let path = Path::new(line.trim());
    let name = path.file_name()?.to_str()?;
    let plain = |path: &Path| {
        let text = path.to_string_lossy().replace('\\', "/");
        match cfg!(windows) {
            true => text.to_lowercase(),
            false => text,
        }
    };
    let inside = path
        .parent()
        .is_some_and(|parent| plain(parent) == plain(dir));
    (inside && name.starts_with(PREFIX) && mime_of(name).is_some()).then(|| name.to_string())
}

/// 一句话末尾那几行图片路径：分成前面的话、各张图的文件名。
pub fn split(text: &str) -> (String, Vec<String>) {
    let dir = dir();
    let mut lines: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    while let Some(name) = lines.last().and_then(|line| dropped_name(line, &dir)) {
        found.push(name);
        lines.pop();
    }
    if found.is_empty() {
        return (text.to_string(), found);
    }
    found.reverse();
    (lines.join("\n").trim_end().to_string(), found)
}

/// 用户的话末尾那几行图片路径：收成图，正文里去掉。
pub fn lift(item: &mut Item) {
    let Body::User { text, images } = &mut item.body else {
        return;
    };
    let (kept, found) = split(text);
    if found.is_empty() {
        return;
    }
    images.extend(found.into_iter().map(|name| Image {
        mime: mime_of(&name).unwrap_or_default().to_string(),
        id: format!("{DROPPED}{name}"),
        name: String::new(),
    }));
    *text = kept;
}

/// `chat.image`：编号是收成的图（`drop:<文件名>`）的给它；不是的回 None（问 agent 实现）。
pub fn dropped(id: &str) -> Option<Result<(String, Vec<u8>)>> {
    let name = id.strip_prefix(DROPPED)?;
    let gone = || ApiError::not_found(tr("未找到图片"));
    let safe = name.starts_with(PREFIX) && !name.contains(['/', '\\']);
    let found = (|| {
        let mime = mime_of(name).filter(|_| safe).ok_or_else(gone)?;
        let bytes = std::fs::read(dir().join(name)).map_err(|_| gone())?;
        Ok((mime.to_string(), bytes))
    })();
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::agent::ItemStatus;

    fn user(text: &str) -> Item {
        Item {
            id: "u1".into(),
            turn: 1,
            at: 0,
            end: None,
            status: ItemStatus::Done,
            body: Body::User {
                text: text.into(),
                images: Vec::new(),
            },
        }
    }

    #[test]
    fn 末尾的图片路径收成图_别的路径照留() {
        let dir = dir();
        let one = dir.join("kuai-img-1-0.png");
        let two = dir.join("kuai-img-1-1.jpg");
        let text = with_paths(
            "看这两张\n还有 /tmp/x.png",
            &[one.to_string_lossy().into(), two.to_string_lossy().into()],
        );
        let mut item = user(&text);
        lift(&mut item);
        let Body::User { text, images } = &item.body else {
            panic!()
        };
        assert_eq!(text, "看这两张\n还有 /tmp/x.png");
        let ids: Vec<&str> = images.iter().map(|image| image.id.as_str()).collect();
        assert_eq!(ids, ["drop:kuai-img-1-0.png", "drop:kuai-img-1-1.jpg"]);
        assert_eq!(images[1].mime, "image/jpeg");

        // 只有图
        let mut item = user(&with_paths("", &[one.to_string_lossy().into()]));
        lift(&mut item);
        assert!(
            matches!(&item.body, Body::User { text, images } if text.is_empty() && images.len() == 1)
        );

        // 别处的同名文件、不是图片的不收
        let other = Path::new("/elsewhere").join("kuai-img-1-0.png");
        for line in [
            other.to_string_lossy().to_string(),
            dir.join("notes.txt").to_string_lossy().into(),
        ] {
            let mut item = user(&format!("看\n\n{line}"));
            lift(&mut item);
            assert!(matches!(&item.body, Body::User { images, .. } if images.is_empty()));
        }
    }

    #[test]
    fn 取图只认存下来的文件名() {
        assert!(dropped("abc:0").is_none());
        for id in [
            "drop:../kuai-img-1-0.png",
            "drop:secret.png",
            "drop:kuai-img-1-0.txt",
        ] {
            assert!(dropped(id).is_some_and(|found| found.is_err()), "{id}");
        }
    }
}
