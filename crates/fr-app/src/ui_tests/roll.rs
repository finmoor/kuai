//! 主机名单：和另一台主机（[`Ui::server`]）真的走一遍加入、允许、不允许、请求、改名、移除、退出。

use fr_core::pass::PassState;
use fr_core::sync::Status;
use fr_ui::app_state::AppState;
use gpui_kit::App;
use serde_json::Value;

use super::*;
use crate::manager::Section;
use crate::testkit::{Server, click_top, find_label, until};

/// `server` 自己听到的登录权。
fn status(server: &Server) -> Status {
    let text = server.kuai(&["api", "sync.status", "{}"]);
    serde_json::from_str(&text).unwrap()
}

/// `server` 的名单里别的主机叫什么。
fn names(server: &Server) -> Vec<String> {
    let text = server.kuai(&["api", "state.get", "{}"]);
    let state: Value = serde_json::from_str(&text).unwrap();
    let list = state["servers"].as_array().cloned().unwrap_or_default();
    list.iter()
        .map(|one| one["name"].as_str().unwrap_or_default().to_string())
        .collect()
}

fn servers(app: &Entity<AppState>, cx: &App) -> Vec<String> {
    let machine = app.read(cx).machine(LOCAL);
    machine.map_or(Vec::new(), |machine| {
        let list = machine.store.servers.iter();
        list.map(|one| one.id.clone()).collect()
    })
}

fn fill(window: &mut gpui_kit::Window, label: &str, text: &str, cx: &mut App) {
    click_label(window, label, cx);
    window.press("ctrl-a", cx);
    window.input(text, cx);
}

fn open(
    section: Section,
    ws: &Entity<Workspace>,
    handle: AnyWindowHandle,
    cx: &mut TestAppContext,
) {
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_host_section(section, window, cx))
    });
}

/// 确认框弹好了就点确定。
async fn confirm(handle: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, closed).await;
}

#[gpui_kit::test]
async fn 用密码加入_拨开关_答复请求_改名_退出(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    let server = ui.server();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;

    // 只有本机：主机页请加入
    open(Section::Hosts, &ws, handle, cx);
    until(cx, handle, "请加入", |window, _| {
        ready(window, "hosts-join")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("hosts-join", cx));
    cx.wait_for(handle, WAIT, settled("join-other")).await;
    in_window(cx, handle, |window, cx| {
        assert!(!ready(window, "join-ok"), "什么都没填");
        window.click("join-other", cx)
    });
    in_window(cx, handle, |window, cx| {
        fill(window, "主机地址", "server", cx);
        fill(window, "用户名", "ops", cx);
        fill(window, "密码", "hunter", cx);
        fill(window, "本机名称", "书房", cx);
        click_top(window, "join-ok", cx);
    });
    let state = app.clone();
    wait(cx, "加入了", move |cx| {
        let id = servers(&state, cx).into_iter().next();
        id.is_some_and(|id| state.read(cx).live_conn(&id).is_some())
    })
    .await;
    let me = status(&server).me;
    until(cx, handle, "对话框写已加入", |window, _| {
        ready(window, "join-ok") && !shown(window, "join-cancel")
    })
    .await;
    in_window(cx, handle, |window, cx| click_top(window, "join-ok", cx));
    cx.wait_for(handle, WAIT, closed).await;
    // 两边都放行，那边看到的是刚填的名字
    let passes = |machine: &str| status(&server).passes.get(machine).copied();
    wait(cx, "那台也能登录这台", |_| {
        passes(&me) == Some(PassState::Login) && names(&server) == ["书房"]
    })
    .await;

    // 它的「连接」页：关掉
    let id = cx.update(|cx| servers(&app, cx)[0].clone());
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.set_host(id.clone(), window, cx))
    });
    open(Section::Conn, &ws, handle, cx);
    until(cx, handle, "开关", |window, _| ready(window, "can-login")).await;
    in_window(cx, handle, |window, cx| window.click("can-login", cx));
    confirm(handle, cx).await;
    wait(cx, "不允许了", |_| passes(&me) == Some(PassState::None)).await;

    // 它请求：右上角提醒，点允许
    server.kuai(&["api", "host.ask", "{}"]);
    // 提醒滑进来的时候点会点空
    until(cx, handle, "请求的提醒", settled("roll-allow")).await;
    in_window(cx, handle, |window, cx| window.click("roll-allow", cx));
    until(cx, handle, "又允许了", |_, _| {
        passes(&me) == Some(PassState::Login)
    })
    .await;

    // 本机的「连接」页：改名，那边跟着变
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.set_host(LOCAL.to_string(), window, cx))
    });
    open(Section::Conn, &ws, handle, cx);
    until(cx, handle, "本机的连接页", |window, _| {
        shown(window, "own-save") && shown(window, "leave-roll")
    })
    .await;
    in_window(cx, handle, |window, cx| fill(window, "名称", "台式机", cx));
    in_window(cx, handle, |window, cx| window.click("own-save", cx));
    wait(cx, "那边看到新名字", |_| {
        names(&server) == ["台式机"]
    })
    .await;
    // 名称和公网地址一起改
    in_window(cx, handle, |window, cx| {
        fill(window, "名称", "书桌", cx);
        fill(window, "公网地址", "desk.example.com:2222", cx)
    });
    in_window(cx, handle, |window, cx| window.click("own-save", cx));
    wait(cx, "那边看到新地址", |_| {
        let said: Value = serde_json::from_str(&server.kuai(&["api", "state.get", "{}"])).unwrap();
        let one = &said["servers"][0];
        let at = one["destination"].as_str().unwrap_or_default();
        one["name"] == "书桌" && at.ends_with("desk.example.com:2222")
    })
    .await;

    // 退出：两边都没有对方了
    in_window(cx, handle, |window, cx| window.click("leave-roll", cx));
    confirm(handle, cx).await;
    let state = app.clone();
    wait(cx, "退出了", move |cx| servers(&state, cx).is_empty()).await;
    wait(cx, "那边也移除了", |_| names(&server).is_empty()).await;
    ui.finish(cx);
}

/// 添加主机时就打开「可连接其他主机」：连上以后生效；移除时两边都不再列对方。
#[gpui_kit::test]
async fn 添加时就允许_连上生效_移除时说清楚(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    let server = ui.server();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    // 菜单打开时有哪几项就定了：读到名单再开
    let state = app.clone();
    until(cx, handle, "读到名单", move |_, cx| {
        fr_ui::roll::view(&state, cx).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("host", cx));
    until(cx, handle, "主机菜单", |window, _| {
        find_label(window, "添加主机…").is_some() && find_label(window, "加入已有主机…").is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        click_label(window, "添加主机…", cx)
    });
    until(cx, handle, "添加主机页", |window, _| {
        ready(window, "can-login") && shown(window, "add-by-code")
    })
    .await;
    // 加入码：没开 SSH 服务的写原因，能重试
    in_window(cx, handle, |window, cx| window.click("add-by-code", cx));
    until(cx, handle, "生成了，或者写着原因", |window, _| {
        shown(window, "join-again")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("add-by-ssh", cx));
    until(cx, handle, "回到表单", |window, _| {
        ready(window, "can-login")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("can-login", cx);
        fill(window, "主机地址", "server", cx);
        fill(window, "用户名", "ops", cx);
        fill(window, "名称", "服务器", cx);
        window.click("add-connect", cx);
    });
    let me = status(&server).me;
    wait(cx, "连上就能登录", |_| {
        status(&server).passes.get(&me) == Some(&PassState::Login)
    })
    .await;
    // 移除
    let id = cx.update(|cx| servers(&app, cx)[0].clone());
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.set_host(id.clone(), window, cx))
    });
    open(Section::Conn, &ws, handle, cx);
    until(cx, handle, "移除主机", |window, _| {
        ready(window, "remove-host")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("remove-host", cx));
    confirm(handle, cx).await;
    let state = app.clone();
    wait(cx, "移除了", move |cx| servers(&state, cx).is_empty()).await;
    ui.finish(cx);
}
