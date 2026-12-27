//! 主机的接入方式：插件自动列出的主机、经插件接入的主机。里面那台是替身（[`Ui::inside`]）。

use fr_core::offers;
use fr_ui::app_state::{AppState, ConnStatus};
use gpui_kit::App;

use super::plugins::install;
use super::*;
use crate::manager::Section;
use crate::testkit::wait_some;

const MANIFEST: &str = r#"protocol = 4
name = "nest"
version = "1.0.0"
about = "x"
run = ["node", "main.js"]

[[reach]]
id = "room"
name = "房间"

[[reach.field]]
id = "door"
label = "门"
required = true

[[reach.field]]
id = "key"
label = "钥匙"
advanced = true

[[hosts]]
id = "list"
name = "清单"

[[hosts]]
id = "bare"
name = "空清单"
"#;

/// 接入方式 `room`：门是 `shut` 的进不去，别的都进到替身的里面。来源 `list` 列两台，乙没开着；`bare` 一台也没有。
fn nest(docker: &Path) -> String {
    r#"
const { fail, serve } = require("./kuai.js");
serve({
  "reach.command": ({ values: { door } }) => {
    if (door === "shut") throw fail("门锁着");
    return { prefix: [DOCKER, "exec", "-i", door], os: "linux" };
  },
  "hosts.list": ({ hosts }) => ({ hosts: hosts === "bare" ? [] : [
    { id: "b", name: "乙", state: "off", reach: { id: "room", values: { door: "b" } } },
    { id: "a", name: "甲", reach: { id: "room", values: { door: "a" } } },
  ] }),
});
"#
    .replace(
        "DOCKER",
        &serde_json::to_string(&docker.to_string_lossy()).unwrap(),
    )
}

/// 窗口里看得见、叫 `text` 的。
fn there(window: &gpui_kit::Window, text: &str) -> bool {
    (window.elements().iter())
        .any(|one| one.visible() && one.label().is_some_and(|label| *label == *text))
}

async fn open(
    cx: &mut TestAppContext,
) -> (Ui, AnyWindowHandle, Entity<Workspace>, Entity<AppState>) {
    let mut ui = Ui::new(cx);
    let docker = ui.inside();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    install(&ui, "nest", (MANIFEST, &nest(&docker)));
    let state = app.clone();
    wait(cx, "列出主机", move |cx| {
        let app = state.read(cx);
        let machine = app.ssh_machine(LOCAL).unwrap_or_default();
        !offers::of(&machine, "reach").is_empty() && app.settings.server("nest.list.a").is_some()
    })
    .await;
    (ui, handle, ws, app)
}

/// 主机连上了。
fn live(app: &Entity<AppState>, id: &str) -> impl FnMut(&App) -> bool + use<> {
    let (app, id) = (app.clone(), id.to_string());
    move |cx| matches!(app.read(cx).status(&id), ConnStatus::Ready(_))
}

/// 从主机菜单换到 `name`。
async fn pick(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &str) {
    in_window(cx, handle, |window, cx| window.click("host", cx));
    let item = name.to_string();
    cx.wait_for(handle, WAIT, move |window, _| {
        host_row(window, &item).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| click_host(window, name, cx));
}

#[gpui_kit::test]
async fn 自动列出的主机_菜单里分段_换过去_另存一份(cx: &mut TestAppContext) {
    let (ui, handle, ws, app) = open(cx).await;
    in_window(cx, handle, |window, cx| window.click("host", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "source-nest/list") && host_row(window, "甲").is_some()
    })
    .await;
    in_window(cx, handle, |window, _| {
        // 没开着的在后面；一台也没列出来的来源留着名字，写一句
        assert!(
            host_row(window, "甲") < host_row(window, "乙"),
            "{}",
            dump(window)
        );
        assert!(shown(window, "source-nest/bare"), "{}", dump(window));
        assert!(shown(window, "source-note"), "{}", dump(window));
    });
    in_window(cx, handle, |window, cx| click_host(window, "甲", cx));
    wait(cx, "连上了甲", live(&app, "nest.list.a")).await;
    assert_eq!(
        cx.update(|cx| ws.read(cx).host().to_string()),
        "nest.list.a"
    );

    // 「连接」页只读，能另存成自己的
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_host_section(Section::Conn, window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "reach-keep"))
        .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "host-save"
    )));
    in_window(cx, handle, |window, cx| window.click("reach-keep", cx));
    cx.wait_for(handle, WAIT, settled("keep-save")).await;
    in_window(cx, handle, |window, cx| {
        window.press("ctrl-a", cx);
        window.input("我的甲", cx);
        window.press("enter", cx);
    });
    let (page, state) = (ws.clone(), app.clone());
    let id = wait_some(cx, "换到另存的那台", move |cx| {
        let host = page.read(cx).host().to_string();
        let server = state.read(cx).settings.server(&host)?.clone();
        (server.name == "我的甲" && server.reach.is_some()).then_some(host)
    })
    .await;
    wait(cx, "连上了另存的", live(&app, &id)).await;
    // 自己的那份能改
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "host-save") && !shown(window, "reach-keep")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 添加主机_经插件接入_改设置重连_插件停用了说明原因(
    cx: &mut TestAppContext,
) {
    let (ui, handle, ws, app) = open(cx).await;
    in_window(cx, handle, |window, cx| window.click("host", cx));
    cx.wait_for(handle, WAIT, |window, _| there(window, "添加主机…"))
        .await;
    in_window(cx, handle, |window, cx| {
        click_label(window, "添加主机…", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| there(window, "房间"))
        .await;
    in_window(cx, handle, |window, cx| click_label(window, "房间", cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "add-connect"))
        .await;
    // 必填的没填：不连，写差哪一格
    in_window(cx, handle, |window, cx| window.click("add-connect", cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "reach-problem"))
        .await;
    // 进不去：写插件说的
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-field", 0usize), cx);
        window.input("shut", cx);
        window.press("enter", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, "add-keep") && ready(window, "add-diagnose")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-field", 0usize), cx);
        window.press("ctrl-a", cx);
        window.input("c", cx);
        window.press("enter", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "add-open"))
        .await;
    in_window(cx, handle, |window, cx| window.click("add-open", cx));
    let page = ws.clone();
    let id = wait_some(cx, "换到添加的那台", move |cx| {
        let host = page.read(cx).host().to_string();
        (host != LOCAL).then_some(host)
    })
    .await;
    wait(cx, "连着", live(&app, &id)).await;

    // 改设置：存了重连
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_host_section(Section::Conn, window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "host-save"))
        .await;
    assert!(!in_window(cx, handle, |window, _| ready(
        window,
        "host-save"
    )));
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-field", 0usize), cx);
        window.press("ctrl-a", cx);
        window.input("shut", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "host-save"))
        .await;
    in_window(cx, handle, |window, cx| window.click("host-save", cx));
    let (state, one) = (app.clone(), id.clone());
    wait(cx, "照新的连，进不去", move |cx| {
        matches!(state.read(cx).status(&one), ConnStatus::Failed(why) if why.contains("门锁着"))
    })
    .await;

    // 插件停用了：写缺哪个，能启用
    ui.kuai(&["plugin", "disable", "nest", "-y"]);
    cx.wait_for(handle, WAIT, |window, _| ready(window, "reach-mend"))
        .await;
    assert!(in_window(cx, handle, |window, _| shown(
        window,
        "reach-problem"
    )));
    // 自动列出的跟着没了
    let state = app.clone();
    wait(cx, "自动列出的没了", move |cx| {
        state.read(cx).settings.server("nest.list.a").is_none()
    })
    .await;
    ui.kuai(&["plugin", "enable", "nest", "-y"]);
    cx.wait_for(handle, WAIT, |window, _| shown(window, "host-save"))
        .await;

    // 用着的自动列出的主机，来源没了：窗口回本机。菜单照打开那一刻的排，先等它重新列出来
    let state = app.clone();
    wait(cx, "重新列出来", move |cx| {
        state.read(cx).settings.server("nest.list.a").is_some()
    })
    .await;
    pick(cx, handle, "甲").await;
    wait(cx, "连上了甲", live(&app, "nest.list.a")).await;
    ui.kuai(&["plugin", "disable", "nest", "-y"]);
    let page = ws.clone();
    wait(cx, "窗口回本机", move |cx| {
        page.read(cx).host() == LOCAL
    })
    .await;
    ui.finish(cx);
}
