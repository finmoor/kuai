//! 往终端里发图片、文件。
//!
//! 终端那条路只能过文字。Claude Code、Codex 这类程序收图片靠的是「贴进来的是一个图片文件的路径」
//! （在本地用它们时拖文件进终端就是这样），所以发过去的其实是路径：
//!
//! - 本机的终端：程序读得到本机的文件，路径直接给它；剪贴板里的图片先存成临时文件。
//! - 服务器上的终端：先把文件传到服务器（`fr_channel::Connection::upload`，kuaid 放在
//!   `~/.kuai/drop/` 下），给它服务器上的路径。本机的终端开在运行环境里、看不到的文件也这样（[`Sees`]）。
//!
//! 每个路径单独作为一次粘贴写进去，后面跟一个空格：这些程序是按「一次粘贴是不是一个图片路径」来认的
//! （[`fr_core::keys::paste_paths`]，手机往终端里发文件也走它）。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Local};
use fr_channel::UploadSource;
use fr_core::i18n::tr;
use fr_core::tf;
use gpui_kit::{ClipboardEntry, ClipboardItem, Image, ImageFormat};

/// 本机终端里贴的图片存成的临时文件，留这么久
const KEEP_LOCAL: Duration = Duration::from_secs(7 * 24 * 3600);

/// 会话里的程序看得到这台电脑上的哪些文件：看不到的先传过去。
#[derive(Clone)]
pub enum Sees {
    /// 开在这台电脑上
    All,
    /// 开在这台电脑的运行环境里：只有它的目录
    Under(String),
    /// 在别的主机上
    None,
}

impl Sees {
    /// `local` 是开在这台电脑上，`dir` 是会话的目录。
    pub fn of(local: bool, runner: Option<&fr_core::runners::Picked>, dir: &str) -> Sees {
        match (local, runner.filter(|picked| !picked.runner.is_empty())) {
            (false, _) => Sees::None,
            (true, Some(_)) => Sees::Under(dir.to_string()),
            (true, None) => Sees::All,
        }
    }

    pub fn file(&self, path: &Path) -> bool {
        match self {
            Sees::All => true,
            Sees::Under(dir) => !dir.is_empty() && path.starts_with(dir),
            Sees::None => false,
        }
    }

    /// 分成看得到的（给路径）和要传的。
    pub fn split(&self, items: Vec<Attachment>) -> (Vec<String>, Vec<Attachment>) {
        let mut paths = Vec::new();
        let mut rest = Vec::new();
        for item in items {
            match item {
                Attachment::File(path) if self.file(&path) => {
                    paths.push(path.to_string_lossy().into_owned())
                }
                item => rest.push(item),
            }
        }
        (paths, rest)
    }
}

/// 要发给终端里的程序的一样东西。
#[derive(Clone)]
pub enum Attachment {
    /// 本机的一个文件
    File(PathBuf),
    /// 剪贴板里的一张图：起好的文件名和原图。发之前在后台转格式（见 [`image_bytes`]）
    Image { name: String, image: Image },
}

impl Attachment {
    /// 显示用的名字，也是传到服务器上用的文件名。
    pub fn name(&self) -> String {
        match self {
            Attachment::File(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned()),
            Attachment::Image { name, .. } => name.clone(),
        }
    }
}

/// 剪贴板里的东西怎么贴（见 [`from_clipboard`]）。
pub enum Pasted {
    /// 文字：原样贴
    Text(String),
    /// 文件或图片：发给程序，贴它们的路径
    Send(Vec<Attachment>),
}

/// 剪贴板里的东西怎么贴。Ctrl+V：有文字贴文字；没有文字（或者只有「[图片]」这种，见
/// [`placeholder_text`]）时有文件（资源管理器里复制的）发文件，只有图片（截图）发图片。`skip_text`（Alt+V，见 `TerminalView::paste_image`）：不看文字，有文件或
/// 图片就发。没有能贴的返回 `None`。不用 `ClipboardItem::text()`：剪贴板里只有文件时它会把几个路径
/// 连在一起当文字。
pub fn from_clipboard(
    item: ClipboardItem,
    skip_text: bool,
    now: DateTime<Local>,
) -> Option<Pasted> {
    let mut text = String::new();
    let mut files = Vec::new();
    let mut image = None;
    for entry in item.into_entries() {
        match entry {
            ClipboardEntry::String(string) => text.push_str(string.text()),
            ClipboardEntry::ExternalPaths(paths) => {
                files.extend(paths.paths().iter().cloned().map(Attachment::File));
            }
            ClipboardEntry::Image(found) => image = image.or(Some(found)),
        }
    }
    let attached = image.is_some() || !files.is_empty();
    if !skip_text && !text.is_empty() && !(attached && placeholder_text(&text)) {
        return Some(Pasted::Text(text));
    }
    // 图片转格式（截图的位图转成 PNG）在发的时候放到后台做
    if files.is_empty()
        && let Some(image) = image
    {
        files.push(image_attachment(image, now));
    }
    (!files.is_empty()).then_some(Pasted::Send(files))
}

/// 微信、QQ 这些复制图片、文件时连带放进剪贴板的字：只有方括号里的几个字（「[图片]」，几张就几个）。
/// 有图片、文件时不当字贴。
pub fn placeholder_text(text: &str) -> bool {
    let mut rest = text.trim();
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        let Some((token, after)) = rest
            .strip_prefix('[')
            .and_then(|inner| inner.split_once(']'))
        else {
            return false;
        };
        if token.is_empty() || token.chars().count() > 20 || token.contains(['[', '\n', '\r']) {
            return false;
        }
        rest = after.trim_start();
    }
    true
}

/// 剪贴板里的图片变成要发的东西：这里只起名字，转格式放到后台（见 [`image_bytes`]）。
pub(crate) fn image_attachment(image: Image, now: DateTime<Local>) -> Attachment {
    let ext = match image.format {
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::Webp => "webp",
        ImageFormat::Svg => "svg",
        _ => "png",
    };
    Attachment::Image {
        name: format!("paste-{}.{ext}", now.format("%m%d-%H%M%S")),
        image,
    }
}

/// 剪贴板里的图片要发的内容。PNG、JPEG、GIF、WebP 原样用（那些程序认这几种），别的（截图常见的
/// 是位图）转成 PNG：大截图要几十到几百毫秒，不在界面线程上调。
pub fn image_bytes(image: Image) -> Result<Vec<u8>, String> {
    match image.format {
        ImageFormat::Png
        | ImageFormat::Jpeg
        | ImageFormat::Gif
        | ImageFormat::Webp
        | ImageFormat::Svg => Ok(image.bytes),
        _ => to_png(&image.bytes),
    }
}

/// [`uploads`] 的结果：要传的（名字和内容），和停在哪个文件夹前面。
pub(crate) type Uploads = (Vec<(String, UploadSource)>, Option<String>);

/// 要传到服务器上的：名字和内容。在后台调：剪贴板里的图片要转格式，网络盘上看一眼是不是文件夹也
/// 可能慢。文件夹传不了，停在第一个文件夹前面：返回它前面的那些，和它的名字。
pub fn uploads(items: Vec<Attachment>) -> Result<Uploads, String> {
    let mut ready = Vec::with_capacity(items.len());
    for item in items {
        let name = item.name();
        let source = match item {
            Attachment::File(path) if path.is_dir() => return Ok((ready, Some(name))),
            Attachment::File(path) => UploadSource::File(path),
            Attachment::Image { image, .. } => UploadSource::Bytes(image_bytes(image)?),
        };
        ready.push((name, source));
    }
    Ok((ready, None))
}

fn to_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let failed = |err: image::ImageError| tf!("无法读取剪贴板图片：{err}", err);
    let decoded = image::load_from_memory(bytes).map_err(failed)?;
    let mut png = Vec::new();
    decoded
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(failed)?;
    Ok(png)
}

/// 本机终端：每样东西在本机的路径。图片转好格式存到只给自己的目录里（[`fr_ui::copies::paste_dir`]，
/// 顺手清掉以前存的、已经过期的）。在后台调。
pub fn local_paths(items: Vec<Attachment>) -> Result<Vec<String>, String> {
    let failed = |err: std::io::Error| tf!("无法保存图片：{err}", err);
    items
        .into_iter()
        .map(|item| match item {
            Attachment::File(path) => Ok(path.to_string_lossy().into_owned()),
            Attachment::Image { name, image } => {
                let bytes = image_bytes(image)?;
                let dir = fr_ui::copies::paste_dir().map_err(failed)?;
                let path = save_image(&dir, &name, &bytes).map_err(failed)?;
                Ok(path.to_string_lossy().into_owned())
            }
        })
        .collect()
}

fn save_image(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    sweep(dir, SystemTime::now());
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, "png"));
    // 同一秒里贴了两张：后面加序号
    for n in 1..1000 {
        let path = match n {
            1 => dir.join(name),
            n => dir.join(format!("{stem}-{n}.{ext}")),
        };
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        // 只给自己读写（目录已经是只给自己的，这里再守一层）
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let created = options.open(&path);
        match created {
            Ok(mut file) => {
                std::io::Write::write_all(&mut file, bytes)?;
                return Ok(path);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::other(tr("同名文件过多")))
}

fn sweep(dir: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > KEEP_LOCAL);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;

    #[test]
    fn 剪贴板里的位图转成_png_别的原样() {
        let now = Local.with_ymd_and_hms(2026, 11, 12, 13, 4, 5).unwrap();
        // 一个 2×1 的位图
        let mut bmp = Vec::new();
        image::RgbImage::from_raw(2, 1, vec![255, 0, 0, 0, 0, 255])
            .unwrap()
            .write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp)
            .unwrap();
        let image = Image::from_bytes(ImageFormat::Bmp, bmp);
        let Attachment::Image { name, image } = image_attachment(image, now) else {
            panic!("应该是图片");
        };
        assert_eq!(name, "paste-1112-130405.png");
        let bytes = image_bytes(image).unwrap();
        assert!(bytes.starts_with(b"\x89PNG"));
        let back = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!(back.into_raw(), [255, 0, 0, 0, 0, 255]);

        let jpeg = Image::from_bytes(ImageFormat::Jpeg, b"jpeg-bytes".to_vec());
        let Attachment::Image { name, image } = image_attachment(jpeg, now) else {
            panic!("应该是图片");
        };
        assert_eq!(name, "paste-1112-130405.jpg");
        assert_eq!(image_bytes(image).unwrap(), b"jpeg-bytes");
        // 坏的图片：报错，不是崩
        let broken = Image::from_bytes(ImageFormat::Bmp, b"not a bitmap".to_vec());
        assert!(image_bytes(broken).is_err());
    }

    #[test]
    fn ctrl_v_先贴文字_alt_v_只发文件和图片() {
        let now = Local.with_ymd_and_hms(2026, 11, 21, 11, 30, 0).unwrap();
        let text = || ClipboardEntry::String(gpui_kit::ClipboardString::new("hi".into()));
        let png = || ClipboardEntry::Image(Image::from_bytes(ImageFormat::Png, b"png".to_vec()));
        let file = || {
            ClipboardEntry::ExternalPaths(gpui_kit::ExternalPaths(
                [local_dir().join("b.png")].into_iter().collect(),
            ))
        };
        let item = |entries: Vec<ClipboardEntry>| ClipboardItem { entries };
        // 结果的样子：文字，或者要发的几样东西的名字
        let pick = |entries, skip_text| match from_clipboard(item(entries), skip_text, now) {
            None => "无".to_string(),
            Some(Pasted::Text(text)) => format!("文字 {text}"),
            Some(Pasted::Send(items)) => {
                let names: Vec<String> = items.iter().map(Attachment::name).collect();
                format!("发 {}", names.join(" "))
            }
        };
        // Ctrl+V
        assert_eq!(pick(vec![text(), png()], false), "文字 hi");
        assert_eq!(pick(vec![png()], false), "发 paste-1121-113000.png");
        assert_eq!(
            pick(vec![png(), file()], false),
            "发 b.png",
            "有文件就不发图"
        );
        assert_eq!(pick(vec![], false), "无");
        // Alt+V：截图工具连带放了文字也发图；只有文字就没有能发的（照旧交给程序）
        assert_eq!(pick(vec![text(), png()], true), "发 paste-1121-113000.png");
        assert_eq!(pick(vec![text(), file()], true), "发 b.png");
        assert_eq!(pick(vec![text()], true), "无");
        // 微信复制的图片连带一个「[图片]」：Ctrl+V 也发图；只有这几个字时照样贴字
        let note = || ClipboardEntry::String(gpui_kit::ClipboardString::new("[图片]".into()));
        assert_eq!(pick(vec![note(), png()], false), "发 paste-1121-113000.png");
        assert_eq!(pick(vec![note(), file()], false), "发 b.png");
        assert_eq!(pick(vec![note()], false), "文字 [图片]");
    }

    #[test]
    fn 认出复制图片时连带的字() {
        for text in [
            "[图片]",
            "[图片][图片]",
            "[图片]\r\n[图片]",
            " [Photo] ",
            "[Animated Sticker]",
        ] {
            assert!(placeholder_text(text), "{text}");
        }
        for text in [
            "",
            "看这个[图片]",
            "[图片] 看这个",
            "[]",
            "[图片",
            "[[图片]]",
            "[这一段话太长了不像是复制图片时连带的那几个字]",
        ] {
            assert!(!placeholder_text(text), "{text}");
        }
    }

    #[test]
    fn 运行环境里只看得到自己的目录() {
        let picked = |runner: &str| fr_core::runners::Picked {
            runner: runner.into(),
            ..Default::default()
        };
        let items = || {
            let file = |path: &str| Attachment::File(PathBuf::from(path));
            vec![file("/work/demo/a.txt"), file("/work/demo-2/b.txt")]
        };
        let direct = |local, runner: Option<&str>, dir| {
            let picked = runner.map(picked);
            Sees::of(local, picked.as_ref(), dir).split(items()).0.len()
        };
        assert_eq!(direct(true, None, "/work/demo"), 2);
        // 说明了不用运行环境的一样
        assert_eq!(direct(true, Some(""), "/work/demo"), 2);
        assert_eq!(direct(true, Some("docker/docker"), "/work/demo"), 1);
        // 新开的工作树：还不知道在哪
        assert_eq!(direct(true, Some("docker/docker"), ""), 0);
        assert_eq!(direct(false, None, "/work/demo"), 0);
    }

    #[test]
    fn 传到服务器时停在文件夹前面() {
        let dir = std::env::temp_dir().join(format!("kuai-upload-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("a.txt"), b"a").unwrap();
        let png = Image::from_bytes(ImageFormat::Png, b"png-bytes".to_vec());
        let items = vec![
            Attachment::File(dir.join("a.txt")),
            image_attachment(png, Local::now()),
            Attachment::File(dir.join("folder")),
            Attachment::File(dir.join("b.txt")),
        ];
        let (ready, folder) = uploads(items).unwrap();
        let names: Vec<&str> = ready.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names.len(), 2);
        assert_eq!(names[0], "a.txt");
        assert!(matches!(&ready[1].1, UploadSource::Bytes(bytes) if bytes == b"png-bytes"));
        assert_eq!(folder.as_deref(), Some("folder"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn 本机贴的图片存成临时文件_同名的加序号() {
        let dir = std::env::temp_dir().join(format!("kuai-attach-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = save_image(&dir, "paste-1.png", b"one").unwrap();
        let second = save_image(&dir, "paste-1.png", b"two").unwrap();
        assert_eq!(first, dir.join("paste-1.png"));
        assert_eq!(second, dir.join("paste-1-2.png"));
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        // 过期的清掉，新的留着
        let old = std::fs::File::options().write(true).open(&first).unwrap();
        old.set_modified(SystemTime::now() - KEEP_LOCAL - Duration::from_secs(60))
            .unwrap();
        drop(old);
        save_image(&dir, "paste-2.png", b"three").unwrap();
        assert!(!first.exists());
        assert!(second.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 这个系统上的一个本机目录（`C:\a`、`/a`）：路径按系统的分隔符拆
    fn local_dir() -> PathBuf {
        PathBuf::from(if cfg!(windows) { r"C:\a" } else { "/a" })
    }

    #[test]
    fn 名字() {
        assert_eq!(
            Attachment::File(local_dir().join("图 1.png")).name(),
            "图 1.png"
        );
        let image = Attachment::Image {
            name: "paste-1.png".into(),
            image: Image::from_bytes(ImageFormat::Png, Vec::new()),
        };
        assert_eq!(image.name(), "paste-1.png");
    }
}
