//! 会话号和会话之间的消息：顶栏上的会话号点了复制，来信、回复画成卡片，点会话号打开那个会话，「会话互联」页
//! 上改编号。

use super::*;
use crate::manager::Section;
use crate::testkit::{find_label, until};

/// 从预设开一个对话会话，回它的编号。
fn talk(ui: &Ui, repo: &std::path::Path, command: &str, at: u32) -> String {
    let cwd = repo.to_string_lossy().into_owned();
    let open = serde_json::json!({
        "agent": "claude",
        "command": command,
        "key": fr_core::task::term_key(&cwd, at),
        "cwd": cwd,
        "text": "你好",
    });
    let opened = ui.kuai(&["api", "chat.open", &open.to_string()]);
    let opened: serde_json::Value = serde_json::from_str(&opened).unwrap();
    opened["id"].as_str().unwrap().to_string()
}

fn label(window: &gpui_kit::Window, id: impl Into<gpui_kit::ElementId>) -> String {
    let one = window.try_find(id);
    one.and_then(|one| one.label().map(|label| label.to_string()))
        .unwrap_or_default()
}

#[gpui_kit::test]
async fn 会话号点了复制_来信是卡片_点会话号打开_编号能改(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "mail");
    let (command, _) = fake_claude(&ui);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    ui.kuai(&["host", "code", "desk"]);

    let near = talk(&ui, &repo, &command, 1);
    let far = talk(&ui, &repo, &command, 2);
    let number = |term: &str| fr_core::session_no::full(&["desk".to_string()], term).unwrap();
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    until(cx, handle, "发信的会话", |window, cx| {
        ws.update(cx, |ws, cx| ws.show_session(&near, window, cx))
    })
    .await;
    let ours = number(&near);
    until(cx, handle, "顶栏上的会话号", |window, _| {
        label(window, "hub-head-number") == ours
    })
    .await;
    // 标题、图标还会来，顶栏停稳了再点
    until(cx, handle, "顶栏停稳", settled("hub-head-number")).await;
    in_window(cx, handle, |window, cx| window.click("hub-head-number", cx));
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(ours.as_str()));

    // 发给另一个会话：送回来的回复是一张卡片
    let theirs = number(&far);
    let ask =
        serde_json::json!({"from": near, "to": theirs, "text": "字段定了没有", "reply": true});
    ui.kuai(&["api", "mail.send", &ask.to_string()]);
    let card = |term: &str| {
        let shown = ui.try_kuai(&["session", "capture", term, "-n", "40"]);
        shown.is_some_and(|shown| shown.contains("kuai-message"))
    };
    until(cx, handle, "回复送回来", |_, _| card(&near)).await;
    until(cx, handle, "回复的卡片", |window, _| {
        find_label(window, &theirs).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, &theirs, cx));
    until(cx, handle, "打开对方的会话", |window, _| {
        label(window, "hub-head-number") == theirs
    })
    .await;
    until(cx, handle, "那边是来信的卡片", |window, _| {
        find_label(window, &ours).is_some()
    })
    .await;

    // 「连接」页：写着编号，改了以后会话号跟着变
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_host_section(Section::Conn, window, cx))
    });
    until(cx, handle, "此主机编号", |window, _| {
        label(window, "host-code") == "desk"
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("host-code-change", cx)
    });
    until(
        cx,
        handle,
        "输入框下面写会话号是什么样",
        |window, _| label(window, "host-code-note").contains("desk-t001"),
    )
    .await;
    ui.kuai(&["host", "code", "work"]);
    until(cx, handle, "别处改了跟着换", |window, _| {
        label(window, "host-code") == "work"
    })
    .await;
}
