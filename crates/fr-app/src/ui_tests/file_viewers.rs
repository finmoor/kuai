//! 文件页里看文件的几样：大纲点了跳、滚动时跟着，图片转了存回去、不看了不留着，PDF 有没有那一页。

use std::sync::Arc;
use std::time::Duration;

use fr_ui::images::LINGER;
use gpui_kit::test::{TestAppContextExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, Image, ImageFormat, ImageSource, ScrollDelta, TestAppContext, Window, point,
    px,
};

use super::file_plugins::{click_row, open_files};
use super::{Ui, WAIT, in_window, shown};

const SOURCE: &str = "file-view-source";
const PREVIEW: &str = "file-view-preview";

// ---------- 大纲 ----------

/// 大纲里高亮着的那一个的字。
fn lit(window: &Window) -> Option<String> {
    let row = |at: usize| window.try_find(("outline-row", at));
    let on = (0..60)
        .filter_map(row)
        .find(|row| row.selected() == Some(true));
    on?.label().map(|label| label.to_string())
}

async fn wait_lit(cx: &mut TestAppContext, handle: AnyWindowHandle, title: &str) {
    let mut now = None;
    for _ in 0..100 {
        now = in_window(cx, handle, |window, cx| {
            window.render_frame(cx);
            lit(window)
        });
        if now.as_deref() == Some(title) {
            return;
        }
        cx.executor().timer(Duration::from_millis(20)).await;
    }
    panic!("高亮的是 {now:?}，不是 {title}");
}

/// 在 `id` 上滚 `down` 那么多，过一会儿再滚（跳过去以后的头一阵滚动不算数）。
async fn scroll(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str, down: f32) {
    std::thread::sleep(Duration::from_millis(450));
    in_window(cx, handle, |window, cx| {
        window.render_frame(cx);
        window.scroll(id, ScrollDelta::Pixels(point(px(0.), px(-down))), cx);
    });
}

#[gpui_kit::test]
async fn 大纲点了跳过去_滚动时跟着高亮_两面都有_没有标题的按不动(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let mut long = String::from("---\ntitle: 说明\n---\n\n");
    for (at, title) in ["安装", "配置", "使用", "升级", "卸载"].iter().enumerate() {
        let level = if at % 2 == 0 { "#" } else { "##" };
        long += &format!("{level} {title}\n\n");
        for line in 0..40 {
            long += &format!("{title}的第 {line} 段。\n\n");
        }
    }
    long += "# 末尾\n\n没了。\n";
    let files = [
        ("a.md", long.as_bytes()),
        ("b.md", "没有标题。\n".as_bytes()),
    ];
    let (handle, _) = open_files(&ui, &files, cx).await;

    // 源文件：开着大纲，光标在开头，front matter 不算标题
    click_row("a.md", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("outline-row", 5usize))
    })
    .await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, ("outline-row", 6usize)));
    });
    in_window(cx, handle, |window, cx| {
        window.click(("outline-row", 2usize), cx)
    });
    wait_lit(cx, handle, "使用").await;
    // 往下滚一点，照位置看到的还是它：真的滚到了顶上
    scroll(cx, handle, "file-body", 30.).await;
    wait_lit(cx, handle, "使用").await;
    scroll(cx, handle, "file-body", -160.).await;
    wait_lit(cx, handle, "配置").await;

    // 预览：同一栏，点了排好的文字滚过去
    in_window(cx, handle, |window, cx| window.click(PREVIEW, cx));
    wait_lit(cx, handle, "安装").await;
    in_window(cx, handle, |window, cx| {
        window.click(("outline-row", 3usize), cx)
    });
    wait_lit(cx, handle, "升级").await;
    scroll(cx, handle, "file-body", 30.).await;
    wait_lit(cx, handle, "升级").await;
    // 末尾的到不了顶上，点了照样高亮它；一滚就照位置来
    in_window(cx, handle, |window, cx| {
        window.click(("outline-row", 5usize), cx)
    });
    wait_lit(cx, handle, "末尾").await;
    scroll(cx, handle, "file-body", -200.).await;
    wait_lit(cx, handle, "卸载").await;

    // 关掉就记着
    in_window(cx, handle, |window, cx| window.click("outline-close", cx));
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "outline"))
        .await;
    in_window(cx, handle, |window, cx| window.click(SOURCE, cx));
    in_window(cx, handle, |window, cx| {
        window.render_frame(cx);
        assert!(!shown(window, "outline"));
        window.click("file-outline", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "outline"))
        .await;

    // 没有标题的：不显示这一栏，按钮按不动
    click_row("b.md", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "file-outline") && !shown(window, "outline")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("file-outline", cx));
    in_window(cx, handle, |window, cx| {
        window.render_frame(cx);
        assert!(!shown(window, "outline"));
    });
    ui.finish(cx);
}

// ---------- 图片 ----------

/// 一张三宽两高的 BMP，一个像素一个颜色。
fn bitmap(first: u8) -> Vec<u8> {
    let (wide, high) = (3u32, 2u32);
    let row = (wide * 3).next_multiple_of(4);
    let size = 54 + row * high;
    let mut bytes = b"BM".to_vec();
    for value in [
        size,
        0,
        54,
        40,
        wide,
        high,
        1 | 24 << 16,
        0,
        row * high,
        0,
        0,
        0,
        0,
    ] {
        bytes.extend(value.to_le_bytes());
    }
    for at in 0..row * high {
        bytes.push(first.wrapping_add(at as u8));
    }
    bytes
}

/// 文件里写的宽、高。
fn sides(path: &std::path::Path) -> (u32, u32) {
    let bytes = std::fs::read(path).unwrap();
    let side = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    (side(18), side(22))
}

fn size_text(window: &Window) -> Option<String> {
    let size = window.try_find("image-size")?;
    size.label().map(|label| label.to_string())
}

#[gpui_kit::test]
async fn 图片转了存回文件_磁盘上变了的不覆盖_存不回的写原因(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let (first, gif) = (
        bitmap(1),
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;",
    );
    let files = [("a.bmp", &first[..]), ("b.gif", &gif[..])];
    let (handle, repo) = open_files(&ui, &files, cx).await;
    let path = repo.join("a.bmp");
    click_row("a.bmp", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "zoom-right") && size_text(window).as_deref() == Some("3 × 2")
    })
    .await;
    // 没转过：没有「保存」
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, "image-save"));
        window.click("zoom-right", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "image-save") && size_text(window).as_deref() == Some("2 × 3")
    })
    .await;
    assert_eq!(sides(&path), (3, 2), "只是显示，文件没动");
    in_window(cx, handle, |window, cx| window.click("image-save", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, "image-save") && size_text(window).as_deref() == Some("2 × 3")
    })
    .await;
    assert_eq!(sides(&path), (2, 3), "存回去了");

    // 转了以后别的程序改了文件：不覆盖，照磁盘上的重新读，说一句
    in_window(cx, handle, |window, cx| window.click("zoom-left", cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "image-save"))
        .await;
    let theirs = [bitmap(77), vec![0; 8]].concat();
    std::fs::write(&path, &theirs).unwrap();
    in_window(cx, handle, |window, cx| window.click("image-save", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, "image-save") && size_text(window).as_deref() == Some("3 × 2")
    })
    .await;
    assert_eq!(std::fs::read(&path).unwrap(), theirs);
    cx.wait_for(handle, WAIT, |window, cx| {
        use gpui_kit::component::WindowExt as _;
        !window.notifications(cx).is_empty()
    })
    .await;

    // 动图存不回：按钮按不动，写着原因
    click_row("b.gif", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| shown(window, "zoom-right"))
        .await;
    in_window(cx, handle, |window, cx| window.click("zoom-right", cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "image-save"))
        .await;
    in_window(cx, handle, |window, cx| {
        let save = window.find("image-save");
        let why = save.label().unwrap_or_default().to_string();
        assert!(why.contains("GIF"), "{why}");
        window.click("image-save", cx);
    });
    cx.executor().timer(Duration::from_millis(300)).await;
    assert_eq!(std::fs::read(repo.join("b.gif")).unwrap(), &gif[..]);
    ui.finish(cx);
}

/// GPUI 自己不会把看过的图去掉，见 [`fr_ui::images::KeptImage`]。
#[gpui_kit::test]
async fn 图片换成别的文件以后_解开的不留着(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let first = bitmap(1);
    // Git 页的改动里先选着第一个文件，选着图的话那边也拿着它
    let files = [("a.txt", &b"a"[..]), ("b.bmp", &first[..])];
    let (handle, _) = open_files(&ui, &files, cx).await;
    // 认内容，不认是哪一份
    let image = Image::from_bytes(ImageFormat::Bmp, first.clone());
    let image = ImageSource::Image(Arc::new(image));
    click_row("b.bmp", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, cx| {
        shown(window, "zoom-right") && image.is_asset_cached(cx)
    })
    .await;
    // 单击打开的那一页换成别的文件
    click_row("a.txt", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "zoom-right"))
        .await;
    cx.run_until_parked();
    // 直接拨过去：一帧一帧等满要画上千帧
    cx.executor().advance_clock(LINGER);
    cx.wait_for(handle, WAIT, |_, cx| !image.is_asset_cached(cx))
        .await;
    ui.finish(cx);
}

// ---------- PDF ----------

/// 打开 `name`，等它显示成卡片（`card`）或者自己的那一页。
async fn open_pdf(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    name: &'static str,
    card: bool,
) {
    click_row(name, handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        // 卡片上的按钮；自己那一页的在顶栏上
        let (on_card, on_head) = (shown(window, "opaque-open"), shown(window, "preview-open"));
        (on_card, on_head) == (card, !card)
    })
    .await;
}

#[gpui_kit::test]
async fn pdf_有那一页就在这里看_嵌不了的给在浏览器中打开_没有的照旧是卡片(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let pdf = b"%PDF-1.7\n".as_slice();
    let files = [
        ("a.pdf", pdf),
        ("b.pdf", pdf),
        ("c.pdf", pdf),
        ("d.pdf", b"not a pdf".as_slice()),
    ];
    let (handle, repo) = open_files(&ui, &files, cx).await;
    let have = |cx: &mut TestAppContext, page: bool, web: bool| {
        cx.update(|cx| {
            fr_ui::pdf_page::pretend(page, cx);
            fr_webview::pretend(web, cx);
        });
    };

    // 带着那一页、嵌得了：在这里看，磁盘上的变了也还在
    have(cx, true, true);
    open_pdf(cx, handle, "a.pdf", false).await;
    std::fs::write(repo.join("a.pdf"), b"%PDF-1.7\nchanged\n").unwrap();
    cx.wait_for(handle, WAIT, |window, _| {
        window
            .try_find("file-size")
            .and_then(|size| size.label().map(|label| label.to_string()))
            .is_some_and(|size| size.starts_with("17"))
    })
    .await;
    in_window(cx, handle, |window, _| {
        assert!(shown(window, "preview-open"));
        assert!(!shown(window, "opaque-open"));
    });
    // 名字是 PDF、内容不是的：卡片
    open_pdf(cx, handle, "d.pdf", true).await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, "opaque-browser"));
    });

    // 嵌不了（Linux）：卡片上给「在浏览器中打开」
    have(cx, true, false);
    open_pdf(cx, handle, "b.pdf", true).await;
    in_window(cx, handle, |window, _| {
        assert!(shown(window, "opaque-browser"));
    });

    // 没带那一页（自己编的）：照旧的卡片
    have(cx, false, true);
    open_pdf(cx, handle, "c.pdf", true).await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, "opaque-browser"));
    });
    ui.finish(cx);
}
