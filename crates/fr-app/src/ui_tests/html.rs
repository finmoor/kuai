//! 文件页里的网页：默认看源文件，点了「预览」才在 Kuai 里打开；显示不了的给「在浏览器中打开」。
//!
//! 测试用的窗口不是真的，嵌不了网页，这里只看它外面的这一圈。网页本身在沙盒里看。

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use fr_ui::TogglePreview;
use gpui_kit::test::{
    ElementSnapshot, TestAppContextExt as _, TestEventExt as _, TestWindowExt as _,
};
use gpui_kit::{AnyWindowHandle, MouseButton, TestAppContext, Window};

use super::{Ui, WAIT, in_window, shown};

const SOURCE: &str = "file-view-source";
const PREVIEW: &str = "file-view-preview";

fn row(at: usize) -> (&'static str, usize) {
    ("tree-row", at)
}

/// 看着的源文件，里面有这段文字。
fn source(window: &Window, text: &str) -> Option<ElementSnapshot> {
    let has = |value: &str| value.contains(text);
    (window.find_all("input-state").into_iter()).find(|input| input.value().is_some_and(has))
}

fn editing(window: &Window, text: &str) -> bool {
    source(window, text).is_some()
}

/// 打开一个有两个网页、一个文本文件的仓库，停在文件页。这台电脑显示不了网页。
async fn open_site(cx: &mut TestAppContext) -> (Ui, PathBuf, AnyWindowHandle) {
    let ui = Ui::new(cx);
    let repo = ui.git_repo("site", &[]);
    std::fs::write(repo.join("a.html"), "<h1>one</h1>\n").unwrap();
    std::fs::write(repo.join("b.html"), "<h1>two</h1>\n").unwrap();
    std::fs::write(repo.join("c.txt"), "text\n").unwrap();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    cx.update(|cx| fr_webview::pretend(false, cx));
    let dir = repo.to_string_lossy().into_owned();
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_local_dir(dir, window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "changes-view"))
        .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.show_side(true, window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, row(2)))
        .await;
    (ui, repo, handle)
}

/// 别的程序（多半是 AI）把一个改过的文件又改了一次：仓库的状态没变，看着预览时也要跟上。
#[gpui_kit::test]
async fn 预览着的网页跟着磁盘(cx: &mut TestAppContext) {
    let (ui, repo, handle) = open_site(cx).await;
    in_window(cx, handle, |window, cx| window.click(row(0), cx));
    cx.wait_for(handle, WAIT, |window, _| editing(window, "one"))
        .await;
    in_window(cx, handle, |window, cx| window.click(PREVIEW, cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "web-outside"))
        .await;
    std::fs::write(repo.join("a.html"), "<h1>changed</h1>\n").unwrap();
    cx.executor().timer(Duration::from_secs(4)).await;
    in_window(cx, handle, |window, cx| window.click(SOURCE, cx));
    cx.wait_for(handle, WAIT, |window, _| editing(window, "changed"))
        .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 网页默认看源文件_预览只对这个文件_没保存的提示(
    cx: &mut TestAppContext,
) {
    let (ui, _, handle) = open_site(cx).await;

    // 打开：源文件，标题行有切换
    in_window(cx, handle, |window, cx| window.click(row(0), cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, PREVIEW))
        .await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, "web-outside"))
    });

    // 改了没保存，切到预览：说明显示的是哪一版，显示不了时能到浏览器里看
    cx.wait_for(handle, WAIT, |window, _| editing(window, "one"))
        .await;
    in_window(cx, handle, |window, cx| {
        let at = source(window, "one").unwrap().bounds().center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
        window.input("typed", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| editing(window, "typed"))
        .await;
    in_window(cx, handle, |window, cx| window.click(PREVIEW, cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "web-outside") && shown(window, "file-saved-only")
    })
    .await;

    // 摆多久都还在：「藏久了就关」（五分钟）不管它
    cx.executor().advance_clock(Duration::from_secs(5 * 60 - 1));
    for _ in 0..20 {
        cx.executor().advance_clock(Duration::from_millis(100));
        in_window(cx, handle, |window, cx| {
            window.render_frame(cx);
            assert!(shown(window, "web-outside"));
        });
    }

    // 网页里按了归 Kuai 的键，照键位表做
    let pressed = Rc::new(Cell::new(false));
    in_window(cx, handle, |window, cx| {
        let keys = fr_ui::keymap::web_keeps(cx);
        for key in ["ctrl-shift-v", "ctrl-p", "ctrl-tab", "ctrl-w"] {
            assert!(keys.iter().any(|kept| kept == key), "{key} 没留给 Kuai");
        }
        let heard = pressed.clone();
        cx.on_action(move |_: &TogglePreview, _| heard.set(true));
        fr_ui::keymap::press("ctrl-shift-v", window, cx);
    });
    assert!(pressed.get());

    // 换一个网页：还是从源文件看起
    in_window(cx, handle, |window, cx| window.click(row(1), cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, SOURCE) && !shown(window, "web-outside")
    })
    .await;
    // 不是网页的没有切换
    in_window(cx, handle, |window, cx| window.click(row(2), cx));
    cx.wait_for(handle, WAIT, |window, _| !shown(window, SOURCE))
        .await;
    ui.finish(cx);
}
