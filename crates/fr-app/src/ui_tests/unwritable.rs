//! 本机的数据目录用不了（没权限、路径不对）：照样能开，界面上有一个默认的工作区。

use super::*;
use crate::testkit::until;

/// 常驻进程装不上、状态文件也写不进去时，补默认工作区那一步原来写不成就重来，直到栈溢出退出。
#[gpui_kit::test]
async fn 数据目录用不了_不反复重写_有一个工作区(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    // 拿一个文件当目录：两个系统上里面都建不了东西
    let home = ui.dir.join("not-a-dir");
    std::fs::write(&home, "").unwrap();
    // SAFETY: 同 `Ui::new`；`Ui` 丢弃时换掉
    unsafe { std::env::set_var("FR_KUAID_HOME", &home) };
    let (_, _, app) = ui.workspace(Ui::settings(), cx);
    wait(cx, "本机的 kuaid 报连不上", {
        let app = app.clone();
        move |cx| app.read(cx).connect_failed(LOCAL)
    })
    .await;
    cx.run_until_parked();
    let names: Vec<String> = cx.update(|cx| {
        let listed = app.read(cx).workspaces_on(LOCAL).unwrap_or_default();
        listed.into_iter().map(|(_, name, _)| name).collect()
    });
    assert_eq!(names, ["默认"]);
    ui.finish(cx);
}

/// 启动时常驻进程正在换新版，头一次没连上：过一会儿自己再连，列出原来的会话。
#[gpui_kit::test]
async fn 启动时本机没连上_自己再连_列出原来的会话(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let cwd = ui.dir.to_string_lossy().into_owned();
    ui.kuai(&["session", "new", "--cwd", &cwd, "--name", "kuai-before"]);
    let good = std::env::var_os("FR_KUAID_HOME").unwrap();
    let bad = ui.dir.join("not-a-dir");
    std::fs::write(&bad, "").unwrap();
    // SAFETY: 同 `Ui::new`；`Ui` 丢弃时换掉
    unsafe { std::env::set_var("FR_KUAID_HOME", &bad) };
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    wait(cx, "本机的 kuaid 报连不上", {
        let app = app.clone();
        move |cx| app.read(cx).connect_failed(LOCAL)
    })
    .await;
    // SAFETY: 同上
    unsafe { std::env::set_var("FR_KUAID_HOME", good) };
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    until(cx, handle, "左栏里原来的会话", |window, _| {
        side_row(window, "hub-term").is_some()
    })
    .await;
    ui.finish(cx);
}
