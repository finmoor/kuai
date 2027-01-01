//! 主机的占用：标题栏右边的按钮和弹层，主机菜单，「管理此主机 → 概览」。

use super::*;
use crate::manager::Section;

/// 主机菜单里第 `row` 台写着什么；菜单没开、没有这台是空的。
fn menu_row(window: &gpui_kit::Window, row: usize) -> Option<String> {
    let row = window.try_find(("host-row", row))?;
    (row.visible()).then(|| row.label().unwrap_or_default().to_string())
}

/// 有读数了：名字里有百分比（`CPU 23%`）。
fn measured(window: &gpui_kit::Window, id: &'static str) -> bool {
    (window.try_find(id)).is_some_and(|element| {
        element.visible() && element.label().is_some_and(|label| label.contains('%'))
    })
}

#[gpui_kit::test]
async fn 标题栏的主机占用_点开看进程和概览_主机菜单列全部主机_停用的到它的连接页(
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

    // 标题栏右边有本机的读数；点开是弹层，Esc、再点一下都关上
    cx.wait_for(handle, WAIT, |window, _| measured(window, "host-status"))
        .await;
    for close in ["escape", ""] {
        in_window(cx, handle, |window, cx| window.click("host-status", cx));
        cx.wait_for(handle, WAIT, |window, _| ready(window, "host-status-over"))
            .await;
        in_window(cx, handle, |window, cx| match close {
            "" => window.click("host-status", cx),
            key => window.press(key, cx),
        });
        cx.wait_for(handle, WAIT, |window, _| {
            window.find_all("host-status-now").is_empty()
        })
        .await;
    }

    // 「概览」：到「管理此主机 → 概览」，有读数
    in_window(cx, handle, |window, cx| window.click("host-status", cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "host-status-over"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("host-status-over", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| measured(window, "overview-cpu"))
        .await;
    cx.read(|cx| {
        let ws = ws.read(cx);
        assert_eq!(ws.host_id(), LOCAL);
        assert!(ws.managing(cx) == Some(Section::Overview));
    });

    // 主机菜单里两台都列着。点停用的那台：窗口换成它，停在「连接」（能在那里启用），不是「概览」
    in_window(cx, handle, |window, cx| window.click("host", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        menu_row(window, 0).is_some_and(|row| row.contains("CPU"))
            && menu_row(window, 1)
                .is_some_and(|row| row.contains("other") && row.contains("已停用"))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("host-row", 1usize), cx)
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

/// 关着机的主机：几次没连上就停，菜单里那台后面是「重新连接」，点了才再连，窗口和菜单都不动。
#[gpui_kit::test]
async fn 几次没连上的主机不再自己连_菜单里能重新连接(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    // 1 号端口没人听：每次都马上被拒绝
    let add = ["host", "add", "asleep", "ssh://nobody@127.0.0.1:1", "-q"];
    let asleep = ui.kuai(&add).trim().to_string();
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).knows_host(&asleep, cx))
        .await;
    cx.update(|cx| app.update(cx, |app, cx| drop(app.connect(&asleep, cx))));
    in_window(cx, handle, |window, cx| window.click("host", cx));
    let connecting =
        |window: &gpui_kit::Window| menu_row(window, 1).is_some_and(|row| row.contains("正在连接"));
    let again = |window: &gpui_kit::Window| ready(window, ("host-again", 1usize));
    cx.wait_for(handle, WAIT, |window, _| connecting(window))
        .await;
    // 两轮，每轮试六次
    cx.wait_for(handle, WAIT * 4, |_, cx| {
        let app = app.read(cx);
        app.gave_up(&asleep) && !app.reconnecting(&asleep) && app.connect_failed(&asleep)
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| again(window)).await;

    // 窗口回到前台：悄悄试，界面上还是没连上
    in_window(cx, handle, |window, cx| {
        app.update(cx, |app, cx| app.retry_now(cx));
        assert!(again(window) && !connecting(window));
    });
    cx.run_until_parked();
    in_window(cx, handle, |window, _| {
        assert!(again(window) && !connecting(window));
    });

    // 点了：写出正在连，还在原来的主机上，菜单没关
    in_window(cx, handle, |window, cx| {
        window.click(("host-again", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| connecting(window))
        .await;
    cx.read(|cx| assert_eq!(ws.read(cx).host_id(), LOCAL));
    // 还是没连上：不从头来一遍
    cx.wait_for(handle, WAIT * 2, |window, _| again(window))
        .await;
    cx.read(|cx| assert!(!app.read(cx).reconnecting(&asleep)));
    ui.finish(cx);
}
