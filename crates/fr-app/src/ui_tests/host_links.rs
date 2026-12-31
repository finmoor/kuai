//! 主机的连接：从主机菜单打开，在标题栏多一个标签；切走、弹成窗口、移回来都不断，关掉标签断开。
//!
//! 桌面只看有没有这一项：测试的窗口放不了系统的控件。

use fr_ssh::link::LinkTo;
use gpui_kit::Focusable as _;

use super::*;
use crate::testkit::{Server, shown, until};

const TAB: (&str, usize) = ("page-link", 0);

/// 另一台主机上开着的终端。
fn terminals(server: &Server) -> Vec<String> {
    let list = server.kuai(&["session", "list", "--json"]);
    let list: serde_json::Value = serde_json::from_str(&list).unwrap();
    let items = list["items"].as_array().into_iter().flatten();
    items
        .map(|item| item["term"].as_str().unwrap().to_string())
        .collect()
}

/// 主机菜单里第 `row` 台后面的「连接」。
async fn link(handle: AnyWindowHandle, row: usize, cx: &mut TestAppContext) {
    in_window(cx, handle, |window, cx| window.click("host", cx));
    until(cx, handle, "菜单里有连接", move |window, _| {
        ready(window, ("host-link", row))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, ("host-link", 0usize)), "本机没有连接");
        window.click(("host-link", row), cx)
    });
}

#[gpui_kit::test]
async fn 从主机菜单打开连接_切走再回来_弹成窗口再移回_关掉断开(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    ui.isolate_shell();
    let server = ui.server();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let host = ui.kuai(&["host", "add", "server", "ops@server", "-q"]);
    let host = host.trim().to_string();
    until(cx, handle, "名单里有它", |_, cx| {
        ws.read(cx).knows_host(&host, cx)
    })
    .await;
    // 先连上：菜单里那台后面画什么照它的系统
    let connecting = cx.update(|cx| app.update(cx, |app, cx| app.connect(&host, cx)));
    connecting.await.expect("没连上另一台");

    // 打开：多一个标签，窗口看着的还是本机
    link(handle, 1, cx).await;
    until(cx, handle, "标题栏上有标签", |window, _| {
        ready(window, TAB) && shown(window, "link-look-term")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        assert_eq!(ws.read(cx).host_id(), LOCAL);
        // 替身的主机就是这台电脑
        assert_eq!(shown(window, "link-look-desk"), cfg!(windows));
        assert!(!shown(window, "side-panel"), "没有左栏");
    });

    // 终端开在那台上，一个
    in_window(cx, handle, |window, cx| {
        if cfg!(windows) {
            window.click("link-look-term", cx);
        }
    });
    wait(cx, "那台上开了终端", |_| {
        terminals(&server).len() == 1
    })
    .await;
    let term = terminals(&server);

    // 切走再回来：标签一直在，还是那个终端
    in_window(cx, handle, |window, cx| window.click("page-ssh", cx));
    until(cx, handle, "到远程页", |window, _| {
        !shown(window, "link-page") && ready(window, TAB)
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(TAB, cx));
    until(cx, handle, "回到连接", |window, _| {
        shown(window, "link-page")
    })
    .await;
    assert_eq!(terminals(&server), term);

    // 再从菜单点：还是那个标签
    in_window(cx, handle, |window, cx| window.click("page-ssh", cx));
    link(handle, 1, cx).await;
    until(cx, handle, "菜单里点也回到它", |window, _| {
        shown(window, "link-page") && !shown(window, ("page-link", 1usize))
    })
    .await;

    // 弹成窗口：这边回到来的那一页，标签留着；终端接上原来那个
    until(cx, handle, "能弹出", |window, _| {
        ready(window, "link-move")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("link-move", cx));
    until(cx, handle, "这边回到远程页", |window, _| {
        !shown(window, "link-page") && ready(window, TAB)
    })
    .await;
    let other = cx.update(|cx| {
        let mut all = cx.windows().into_iter();
        all.find(|one| *one != handle).expect("没有新窗口")
    });
    until(cx, other, "新窗口里有连接页", |window, _| {
        shown(window, "link-page") && ready(window, "link-move")
    })
    .await;
    cx.run_until_parked();
    assert_eq!(terminals(&server), term);

    // 移回来：那个窗口关了，这边看着它
    in_window(cx, other, |window, cx| window.click("link-move", cx));
    until(cx, handle, "移回来了", |window, _| {
        shown(window, "link-page")
    })
    .await;
    cx.update(|cx| assert!(!cx.windows().contains(&other), "窗口没关"));
    assert_eq!(terminals(&server), term);

    // 关掉标签：终端里没有程序在跑，不问；回到来的那一页，那台上的终端也结束了
    let closing = ("link-close", 0usize);
    until(cx, handle, "能关", move |window, _| {
        ready(window, closing)
    })
    .await;
    // 接上了才能关得掉：新开的画面要等一会儿
    let page = in_window(cx, handle, |_, cx| {
        ws.read(cx).link_shown().expect("没在看连接")
    });
    wait(cx, "终端接上", |cx| page.read(cx).terminal_ready(cx)).await;
    in_window(cx, handle, |window, cx| window.click(closing, cx));
    until(cx, handle, "标签没了", |window, _| {
        !shown(window, TAB) && !shown(window, "link-page")
    })
    .await;
    wait(cx, "那台上的终端结束了", |_| {
        terminals(&server).is_empty()
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 连不上的写原因_关掉就回来(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    // 没有替身：`.invalid` 解析不出来
    let host = ui.kuai(&["host", "add", "far", "nobody@far.invalid", "-q"]);
    let host = host.trim().to_string();
    until(cx, handle, "名单里有它", |_, cx| {
        ws.read(cx).knows_host(&host, cx)
    })
    .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.link_to(&LinkTo::Machine(host.clone()), None, window, cx)
        })
    });
    until(cx, handle, "写着连不上", |window, _| {
        ready(window, "link-again")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        let page = ws.read(cx).link_shown().expect("没在看连接");
        assert!(page.read(cx).focus_handle(cx).is_focused(window));
        window.click("link-quit", cx)
    });
    until(cx, handle, "标签没了", |window, _| !shown(window, TAB)).await;
    ui.finish(cx);
}
