//! 文件页里看文件的几样：大纲点了跳、滚动时跟着，图片转了存回去，PDF 有没有那一页。

use std::time::Duration;

use gpui_kit::test::{TestAppContextExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, ScrollDelta, TestAppContext, Window, point, px};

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
