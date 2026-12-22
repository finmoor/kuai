//! 主机的占用：会话页左栏底部的一行和弹窗，「管理此主机 → 概览」。

use super::*;
use crate::manager::Section;

/// 第 `row` 台在弹窗里那一行写着什么；弹窗没开、没有这台是空的。
fn pop_row(window: &gpui_kit::Window, row: usize) -> Option<String> {
    let row = window.try_find(("hosts-pop-row", row))?;
    (row.visible()).then(|| row.label().unwrap_or_default().to_string())
}

/// 有读数了：名字里有百分比（`CPU 23%`）。
fn measured(window: &gpui_kit::Window, id: &'static str) -> bool {
    (window.try_find(id)).is_some_and(|element| {
        element.visible() && element.label().is_some_and(|label| label.contains('%'))
    })
}

#[gpui_kit::test]
async fn 左栏的主机占用_弹窗列全部主机_点本机看概览_点停用的到它的连接页(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    // 另一台主机：停用着，不会去连
    let other = ui.kuai(&[
        "host",
        "add",
        "other",
        "nobody@127.0.0.1",
        "--enabled",
        "no",
        "-q",
    ]);
    let other = other.trim().to_string();
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).knows_host(&other, cx))
        .await;

    // 左栏底部那一行有本机的读数；点开，两台都列着
    cx.wait_for(handle, WAIT, |window, _| measured(window, "hosts-row"))
        .await;
    in_window(cx, handle, |window, cx| window.click("hosts-row", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        pop_row(window, 0).is_some_and(|row| row.contains("已连接"))
            && pop_row(window, 1).is_some_and(|row| row.contains("other") && row.contains("已停用"))
    })
    .await;

    // Esc 关上；再点开，再点那一行也关上
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    let closed = |window: &mut gpui_kit::Window, _: &mut gpui_kit::App| {
        window.find_all(("hosts-pop-row", 0usize)).is_empty()
    };
    cx.wait_for(handle, WAIT, closed).await;
    in_window(cx, handle, |window, cx| window.click("hosts-row", cx));
    cx.wait_for(handle, WAIT, |window, _| pop_row(window, 0).is_some())
        .await;
    in_window(cx, handle, |window, cx| window.click("hosts-row", cx));
    cx.wait_for(handle, WAIT, closed).await;

    // 点本机：到「管理此主机 → 概览」，有读数
    in_window(cx, handle, |window, cx| window.click("hosts-row", cx));
    cx.wait_for(handle, WAIT, |window, _| pop_row(window, 0).is_some())
        .await;
    in_window(cx, handle, |window, cx| {
        window.click(("hosts-pop-row", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| measured(window, "overview-cpu"))
        .await;
    cx.read(|cx| {
        let ws = ws.read(cx);
        assert_eq!(ws.host_id(), LOCAL);
        assert!(ws.managing(cx) == Some(Section::Overview));
    });

    // 回到会话页，点停用的那台：窗口换成它，停在「连接」（能在那里启用），不是「概览」
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.set_host(LOCAL.to_string(), window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "hosts-row"))
        .await;
    in_window(cx, handle, |window, cx| window.click("hosts-row", cx));
    cx.wait_for(handle, WAIT, |window, _| pop_row(window, 1).is_some())
        .await;
    in_window(cx, handle, |window, cx| {
        window.click(("hosts-pop-row", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, cx| {
        let ws = ws.read(cx);
        ws.host_id() == other
            && ws.managing(cx) == Some(Section::Conn)
            && window.find_all("overview-cpu").is_empty()
    })
    .await;
    ui.finish(cx);
}
