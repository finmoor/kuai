//! 对话里发的图片。终端那条路只能过文字：图片存到 `~/.kuai/drop/`（[`crate::files`]，过期自己清），在 kuaid
//! 里路径接在这句话后面。交给程序时：
//!
//! - 把单独贴的一个图片路径换成附件的（[`fr_core::program::Term::attach`]）：先贴字，再一张张贴路径
//!   （[`super::talk`] 的 `send`）。记录里是图本身，由 agent 实现给（`records.image`）。
//! - 插件自己发话的：路径另外给它（`act.send` 的 `images`）。
//! - 别的：路径跟着这句话一起交，程序自己去读。记录里这句话末尾是那几行路径，显示时收成图（[`lift`]）。
//!
//! 新建对话的第一句话还没交以前也这样收（[`held`]）。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use fr_core::agent::{Body, Image, Item, NewImage, Queued};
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

/// 一句话末尾的图片路径（一行一个；没换成附件的，和前面的字隔一个空格；有的程序给单独贴的路径加上引号）：
/// 分成前面的话、各张图的路径。
pub fn split(text: &str) -> (String, Vec<String>) {
    let dir = dir();
    let own = dir.to_string_lossy().len() + 1;
    let mut left = text.trim_end();
    let mut found = Vec::new();
    loop {
        let start = left.rfind('\n').map_or(0, |at| at + 1);
        let line = &left[start..];
        let quote = (line.chars().last()).filter(|last| matches!(last, '"' | '\''));
        let bare = quote.map_or(line, |quote| &line[..line.len() - quote.len_utf8()]);
        // 从存图片的目录开头起，到这一行（引号里）的末尾
        let at = (bare.rfind(PREFIX).and_then(|name| name.checked_sub(own)))
            .filter(|&at| bare.is_char_boundary(at) && dropped_name(&bare[at..], &dir).is_some());
        let Some(at) = at else {
            break;
        };
        let before = match quote {
            Some(quote) => bare[..at].strip_suffix(quote),
            None => Some(&bare[..at]),
        };
        let Some(before) =
            before.filter(|before| before.chars().last().is_none_or(char::is_whitespace))
        else {
            break;
        };
        found.push(bare[at..].to_string());
        left = left[..start + before.len()].trim_end();
    }
    if found.is_empty() {
        return (text.to_string(), found);
    }
    found.reverse();
    (left.to_string(), found)
}

/// 开成终端的第一句话末尾一行一个的图片路径（各端用 [`fr_core::agent::with_paths`] 接的），这台主机上有这个文件的：
/// 分成前面的话、各张图的路径。
pub fn apart(text: &str) -> (&str, Vec<&str>) {
    let (mut left, mut found) = (text.trim_end(), Vec::new());
    loop {
        let start = left.rfind('\n').map_or(0, |at| at + 1);
        let line = left[start..].trim();
        if !is_path(line) || !Path::new(line).is_file() {
            break;
        }
        found.push(line);
        left = left[..start].trim_end();
    }
    found.reverse();
    match found.is_empty() {
        true => (text, found),
        false => (left, found),
    }
}

/// 整句就是一个图片路径：程序自己会把它换成附件。
pub fn is_path(text: &str) -> bool {
    let text = text.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
    let rooted = text.starts_with(['/', '~', '\\'])
        || text
            .get(1..3)
            .is_some_and(|two| two == ":\\" || two == ":/");
    let image = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"];
    rooted && !text.contains('\n') && image.iter().any(|ext| text.ends_with(ext))
}

/// 程序记的一条换成给人看的：用户的话见 [`lift`]，写记忆的那一步见 [`crate::memory::noted`]。
pub fn shown(item: &mut Item) {
    lift(item);
    crate::memory::noted(item);
}

/// 用户的话照他写的显示：开头垫的字去掉（见 [`fr_core::keys::said`]），末尾那几行图片路径收成图。
pub fn lift(item: &mut Item) {
    let Body::User { text, images } = &mut item.body else {
        return;
    };
    let written = fr_core::keys::unsaid(text);
    let written = fr_core::mail::unhinted(written);
    if written.len() < text.len() {
        *text = written.to_string();
    }
    let (kept, found) = split(text);
    images.extend(shots(&found));
    *text = kept;
}

/// 这几个路径收成的图。
fn shots(paths: &[String]) -> Vec<Image> {
    let dir = dir();
    let names = paths.iter().filter_map(|path| dropped_name(path, &dir));
    (names.map(|name| Image {
        mime: mime_of(&name).unwrap_or_default().to_string(),
        id: format!("{DROPPED}{name}"),
        name: String::new(),
    }))
    .collect()
}

/// kuaid 替人拿着的第一句话，照「排着的话」报（已经算交出去了的：撤不回）：附在后面给 AI 的说明不显示，图片路径收成图。
pub fn held(text: &str) -> Queued {
    let (kept, found) = split(fr_core::mail::unhinted(text));
    Queued::first(&kept, shots(&found))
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
    fn 第一句话末尾的图片路径分开() {
        let home = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&home.0).unwrap();
        let file = |name: &str| {
            let path = home.0.join(name);
            std::fs::write(&path, "x").unwrap();
            path.to_string_lossy().into_owned()
        };
        let (one, two, note) = (file("a b.png"), file("c.JPG"), file("说明.txt"));
        let gone = home.0.join("没有.png").to_string_lossy().into_owned();
        let text = fr_core::agent::with_paths("看图\n第二行", &[one.clone(), two.clone()]);
        assert_eq!(apart(&text), ("看图\n第二行", vec![&*one, &*two]));
        assert_eq!(apart(&one), ("", vec![&*one]));
        // 不是图片、没有这个文件、写在话里的：照原样
        let text = format!("{one}\n\n{note}");
        assert_eq!(apart(&text), (&*text, vec![]));
        for text in [&format!("看 {one}"), &gone, "看图\n", "a.png"] {
            assert_eq!(apart(text), (text, vec![]));
        }
        assert_eq!(apart(&format!("{gone}\n{two}")), (&*gone, vec![&*two]));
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

        // 感叹号前面垫的字
        let mut item = user(&fr_core::keys::said(
            "!123 看看",
            fr_core::program::Program::CODEX,
        ));
        lift(&mut item);
        assert!(matches!(&item.body, Body::User { text, .. } if text == "!123 看看"));

        // 只有图
        let mut item = user(&with_paths("", &[one.to_string_lossy().into()]));
        lift(&mut item);
        assert!(
            matches!(&item.body, Body::User { text, images } if text.is_empty() && images.len() == 1)
        );

        // 没换成附件的跟在字后面，隔一个空格
        let (one, two) = (one.to_string_lossy(), two.to_string_lossy());
        let (words, paths) = split(&format!("看这两张 {one} {two}"));
        assert_eq!(
            (words.as_str(), paths),
            ("看这两张", vec![one.to_string(), two.to_string()])
        );
        // 紧挨着字的不是我们写的
        assert!(split(&format!("看{one}")).1.is_empty());
        // 程序加了引号的一起去掉；只有一边的、紧挨着字的不是
        for quoted in [format!("\"{one}\""), format!("'{one}'")] {
            assert_eq!(split(&quoted), (String::new(), vec![one.to_string()]));
            let (words, paths) = split(&format!("看这张\n{quoted}"));
            assert_eq!((words.as_str(), paths), ("看这张", vec![one.to_string()]));
        }
        for odd in [format!("{one}\""), format!("看\"{one}\"")] {
            assert_eq!(split(&odd), (odd.clone(), Vec::new()));
        }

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
    fn 整句是不是一个图片路径() {
        for text in [
            "C:\\a b\\c.PNG",
            " /tmp/x.jpg ",
            "~/x.webp",
            "\"D:/x y.gif\"",
        ] {
            assert!(is_path(text), "{text}");
        }
        for text in ["看 C:\\a.png", "/tmp/x.txt", "a.png", "/a.png\n/b.png", ""] {
            assert!(!is_path(text), "{text}");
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
