//! 输入框里附的图片、文件（对话页和新建会话页同一套）：Ctrl+V 贴、拖进来、点回形针选。
//!
//! 发出去时图片原样交给程序（[`NewImage`]，PNG、JPEG、GIF、WebP，别的转成 PNG）；别的文件给路径：
//! 本机的会话直接给本机的路径，主机上的先传到主机（`~/.kuai/drop/`），给主机上的路径，写在话的后面。

use std::path::Path;
use std::sync::Arc;

use fr_channel::{Connection, UploadItem, UploadSource};
use fr_core::agent::{IMAGE_MAX, NewImage};
use fr_core::i18n::tr;
use fr_core::tf;
use fr_term::terminal::Attachment;
use fr_ui::{fonts, ui};
use futures::StreamExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 要和下一条消息一起发的一样东西。
#[derive(Clone)]
pub struct Draft {
    pub attachment: Attachment,
    pub(crate) name: SharedString,
    /// 图片的预览；不是图片是 None
    pub(crate) preview: Option<ImageSource>,
}

impl Draft {
    pub fn new(attachment: Attachment) -> Draft {
        let (name, preview) = match &attachment {
            Attachment::File(path) => (
                SharedString::from(attachment.name()),
                is_image_path(path).then(|| ImageSource::from(path.clone())),
            ),
            Attachment::Image { name, image } => (
                SharedString::from(name.clone()),
                Some(ImageSource::from(Arc::new(image.clone()))),
            ),
        };
        Draft {
            attachment,
            name,
            preview,
        }
    }
}

/// 输入框下面附着的。
#[derive(Default)]
pub struct Drafts(pub Vec<Draft>);

/// 按扩展名看是不是图片（预览、发的时候当图片）。
pub(crate) fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
            )
        })
}

/// 剪贴板里的图片、文件（[`fr_term::terminal::from_clipboard`] 认的），没有是空的。
pub fn from_clipboard(item: &ClipboardItem) -> Vec<Attachment> {
    match fr_term::terminal::from_clipboard(item.clone(), true, chrono::Local::now()) {
        Some(fr_term::terminal::Pasted::Send(files)) => files,
        _ => Vec::new(),
    }
}

/// 粘贴的东西里有没有要贴进输入框的字（「[图片]」这种不算，见
/// [`fr_term::terminal::placeholder_text`]）。
pub fn has_text(item: &ClipboardItem) -> bool {
    item.entries().iter().any(|entry| {
        matches!(entry, ClipboardEntry::String(text) if !fr_term::terminal::placeholder_text(text.text()))
    })
}

/// 准备好要发的：图片、别的文件（本机的路径，或者要传到主机上的）。
pub struct Prepared {
    pub images: Vec<NewImage>,
    /// 程序看得到的：直接给的路径
    pub paths: Vec<String>,
    /// 看不到的：要先传上去的（名字、内容）
    pub uploads: Vec<(String, UploadSource)>,
}

/// 附件里要发的（不带预览：预览的图不能交给后台线程）。
pub fn attachments(drafts: &[Draft]) -> Vec<Attachment> {
    drafts
        .iter()
        .map(|draft| draft.attachment.clone())
        .collect()
}

/// 把附件分成图片和文件，图片读出来、转好格式。在后台调（读文件、转格式会卡）。
pub fn prepare(items: Vec<Attachment>, sees: &Sees) -> Result<Prepared, String> {
    let mut out = Prepared {
        images: Vec::new(),
        paths: Vec::new(),
        uploads: Vec::new(),
    };
    for item in items {
        let name = item.name();
        let bytes = match item {
            Attachment::Image { image, .. } => fr_term::terminal::image_bytes(image)?,
            Attachment::File(path) if is_image_path(&path) => {
                std::fs::read(&path).map_err(|err| tf!("无法读取 {name}：{err}", name, err))?
            }
            Attachment::File(path) if path.is_dir() => {
                return Err(tf!("无法发送文件夹：{name}", name));
            }
            Attachment::File(path) => {
                match sees.file(&path) {
                    true => out.paths.push(path.to_string_lossy().into_owned()),
                    false => out.uploads.push((name, UploadSource::File(path))),
                }
                continue;
            }
        };
        let (mime, bytes) =
            image_payload(bytes).ok_or_else(|| tf!("无法读取图片：{name}", name))?;
        if bytes.len() > IMAGE_MAX {
            return Err(tf!("图片过大：{name}", name));
        }
        out.images.push(NewImage {
            mime: mime.to_string(),
            data: fr_core::b64::encode(&bytes),
            name,
        });
    }
    Ok(out)
}

/// 图片的类型和要发的内容：PNG、JPEG、GIF、WebP 原样，别的（位图）转成 PNG。认不出是 None。
fn image_payload(bytes: Vec<u8>) -> Option<(&'static str, Vec<u8>)> {
    let format = image::guess_format(&bytes).ok()?;
    let mime = match format {
        image::ImageFormat::Png => "image/png",
        image::ImageFormat::Jpeg => "image/jpeg",
        image::ImageFormat::Gif => "image/gif",
        image::ImageFormat::WebP => "image/webp",
        _ => {
            let decoded = image::load_from_memory(&bytes).ok()?;
            let mut png = Vec::new();
            decoded
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .ok()?;
            return Some(("image/png", png));
        }
    };
    Some((mime, bytes))
}

/// 把要传的文件传到主机上，返回主机上的路径。
pub async fn upload(
    conn: Arc<Connection>,
    files: Vec<(String, UploadSource)>,
) -> Result<Vec<String>, String> {
    let mut paths = Vec::new();
    for (name, source) in files {
        let mut stream = conn.upload(&name, source);
        let mut done = None;
        while let Some(item) = stream.next().await {
            match item {
                Ok(UploadItem::Done(remote)) => done = Some(remote),
                Ok(UploadItem::Progress { .. }) => {}
                Err(err) => {
                    return Err(tf!(
                        "上传 {name} 失败：{err}",
                        name,
                        err = format!("{err:#}")
                    ));
                }
            }
        }
        paths.push(done.ok_or_else(|| tf!("上传 {name} 失败", name))?);
    }
    Ok(paths)
}

pub use fr_core::agent::with_paths;
pub use fr_term::terminal::Sees;

/// 输入框上方附着的一排（第六版 `.atts`）：图片是缩略图（点了看大图），别的是文件名；右上角的 ×
/// 去掉它。
pub fn strip(
    id: &'static str,
    drafts: &[Draft],
    remove: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    open: impl Fn(ImageSource, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Option<AnyElement> {
    if drafts.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let (border, fg, bg, muted, primary) = (
        theme.border,
        theme.foreground,
        theme.background,
        theme.muted_foreground,
        theme.primary,
    );
    let items = drafts.iter().enumerate().map(|(at, draft)| {
        let remove = remove.clone();
        let open = open.clone();
        let close = div()
            .id((id, at))
            .test_support()
            .absolute()
            .top(px(-6.))
            .right(px(-6.))
            .size(px(18.))
            .rounded_full()
            .bg(fg)
            .text_color(bg)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(Icon::new(IconName::X).size(px(10.)))
            .tooltip(|window, cx| ui::tip(tr("移除"), window, cx))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                remove(at, window, cx)
            });
        let body = match &draft.preview {
            Some(source) => {
                let shown = source.clone();
                div()
                    .id((SharedString::from(format!("{id}-thumb")), at))
                    .size(px(56.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(border)
                    .cursor_pointer()
                    .hover(|s| s.border_color(primary))
                    .child(img(source.clone()).size_full().object_fit(ObjectFit::Cover))
                    .on_click(move |_, window, cx| open(shown.clone(), window, cx))
                    .into_any_element()
            }
            None => h_flex()
                .h(px(56.))
                .max_w(px(220.))
                .px(px(10.))
                .gap(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(border)
                .text_size(fonts::chat_px(12.))
                .child(ui::icon(IconName::FileText).text_color(muted))
                .child(
                    ui::clipped(
                        (SharedString::from(format!("{id}-name")), at),
                        draft.name.clone(),
                    )
                    .flex_1(),
                )
                .into_any_element(),
        };
        div().relative().flex_none().child(body).child(close)
    });
    Some(
        h_flex()
            .gap(px(8.))
            .flex_wrap()
            .pb(px(10.))
            .children(items)
            .into_any_element(),
    )
}

/// 看大图：盖住整页，点一下关掉。
pub fn zoom(
    id: &'static str,
    source: ImageSource,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    cover(id, whole(source), close).into_any_element()
}

/// 看几张里的一张（`at`、一共几张）：两边的箭头换，下面写第几张。`turn`：换到后一张（true）、前一张。
pub fn gallery(
    id: &'static str,
    body: AnyElement,
    (at, count): (usize, usize),
    turn: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let arrow = |forward: bool| {
        let turn = turn.clone();
        let (id, icon) = match forward {
            true => ("zoom-next", IconName::ChevronRight),
            false => ("zoom-prev", IconName::ChevronLeft),
        };
        let button = div()
            .id(id)
            .test_support()
            .size(px(40.))
            .rounded_full()
            .bg(black().opacity(0.5))
            .hover(|s| s.bg(black().opacity(0.8)))
            .text_color(white())
            .flex()
            .items_center()
            .justify_center()
            .child(Icon::new(icon).size(px(20.)))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                turn(forward, window, cx)
            });
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .map(|el| match forward {
                true => el.right(px(16.)),
                false => el.left(px(16.)),
            })
            .flex()
            .items_center()
            .child(button)
    };
    let many = count > 1;
    cover(id, body, close)
        .when(many && at > 0, |el| el.child(arrow(false)))
        .when(many && at + 1 < count, |el| el.child(arrow(true)))
        .when(many, |el| {
            el.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(16.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(3.))
                            .rounded_full()
                            .bg(black().opacity(0.5))
                            .text_size(px(12.5))
                            .text_color(white())
                            .child(format!("{} / {count}", at + 1)),
                    ),
            )
        })
        .into_any_element()
}

/// 整张图：放不下的缩小。
pub fn whole(source: ImageSource) -> AnyElement {
    img(source)
        .max_w_full()
        .max_h_full()
        .object_fit(ObjectFit::ScaleDown)
        .into_any_element()
}

fn cover(
    id: &'static str,
    body: AnyElement,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .bg(black().opacity(0.72))
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .cursor_pointer()
        .on_click(move |event, window, cx| {
            // 双击缩略图打开的，第二下落在这里，不算关
            if event.click_count() < 2 {
                close(window, cx);
            }
        })
        .child(body)
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::image_payload;

    #[test]
    fn 图片的类型() {
        // 1x1 的 PNG
        let png = fr_core::b64::decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
        )
        .unwrap();
        assert_eq!(image_payload(png).map(|(mime, _)| mime), Some("image/png"));
        assert_eq!(image_payload(b"not an image".to_vec()), None);
    }
}
